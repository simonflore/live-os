// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Reads the part of SFZ a piano set needs. SFZ is an open, plain-text format: headers
//! (`<control>`, `<global>`, `<master>`, `<group>`, `<region>`) followed by `opcode=value` pairs,
//! where a region inherits every opcode of the headers above it.
//!
//! Kept: the opcodes the open piano sets use (keys, velocities, pitch, volume, velocity tracking,
//! release time, release triggers with their decay, CC triggers for pedal noise, round robin by
//! random, exclusive groups). Anything else is listed in [`Instrument::ignored`] so the converter
//! can say what it left out.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// When a region sounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Trigger {
    /// On key down.
    Attack,
    /// On key up (or pedal up for a held key): key-up noise, string resonance.
    Release,
    /// When a controller moves into `on_lo..=on_hi` (pedal noise).
    Cc { cc: u8, lo: u8, hi: u8 },
}

/// How a region's sample plays past its loop points.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoopMode {
    /// Plays to its end once (SFZ `no_loop`).
    #[default]
    NoLoop,
    /// Plays to its end whatever the key does (`one_shot`).
    OneShot,
    /// Loops until the voice has faded out (`loop_continuous`).
    Continuous,
    /// Loops while the key is held, then plays on to its end (`loop_sustain`).
    Sustain,
}

/// One region, with everything it inherited resolved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Region {
    pub sample: PathBuf,
    pub lokey: i32,
    pub hikey: i32,
    pub lovel: u8,
    pub hivel: u8,
    pub pitch_keycenter: i32,
    /// Cents per key; 0 plays every key at the recorded pitch.
    pub pitch_keytrack: f32,
    pub tune_cents: f32,
    pub volume_db: f32,
    /// 0..100: how much velocity changes loudness.
    pub amp_veltrack: f32,
    /// Seconds to fade after release.
    pub ampeg_release: f32,
    pub trigger: Trigger,
    /// dB lost per second the key was held, for release regions.
    pub rt_decay: f32,
    pub lorand: f32,
    pub hirand: f32,
    pub group: i32,
    pub off_by: i32,
    #[serde(default)]
    pub loop_mode: LoopMode,
    /// The loop's first and last frame (inclusive), in the sample's own frames; 0/0 takes the
    /// loop the WAV file names, if any.
    #[serde(default)]
    pub loop_start: u32,
    #[serde(default)]
    pub loop_end: u32,
}

impl Region {
    /// Whether the region loops, and where: `(start, end exclusive)` within `frames`.
    pub fn looped(&self, frames: usize) -> Option<(usize, usize)> {
        if !matches!(self.loop_mode, LoopMode::Continuous | LoopMode::Sustain) {
            return None;
        }
        let start = self.loop_start as usize;
        let end = (self.loop_end as usize + 1).min(frames);
        (end > start + 16).then_some((start, end))
    }
}

/// A parsed SFZ file.
#[derive(Debug, Default)]
pub struct Instrument {
    pub regions: Vec<Region>,
    pub ignored: BTreeMap<String, usize>,
}

fn note_number(v: &str) -> Option<i32> {
    if let Ok(n) = v.parse::<i32>() {
        return Some(n);
    }
    let v = v.to_ascii_lowercase();
    let mut c = v.chars();
    let base = match c.next()? {
        'c' => 0,
        'd' => 2,
        'e' => 4,
        'f' => 5,
        'g' => 7,
        'a' => 9,
        'b' => 11,
        _ => return None,
    };
    let rest: String = c.collect();
    let (acc, oct) = if let Some(r) = rest.strip_prefix('#') {
        (1, r)
    } else if let Some(r) = rest.strip_prefix('b') {
        (-1, r)
    } else {
        (0, rest.as_str())
    };
    // SFZ: middle C (60) is c4.
    Some(base + acc + (oct.parse::<i32>().ok()? + 1) * 12)
}

/// Splits the text into (header or opcode) tokens. Values may hold spaces (sample paths), so a
/// value runs until the next `name=` or `<header>`.
fn tokens(text: &str) -> Vec<(String, Option<String>)> {
    let mut clean = String::new();
    for line in text.lines() {
        let line = match line.find("//") {
            Some(i) => &line[..i],
            None => line,
        };
        clean.push_str(line);
        clean.push('\n');
    }
    // Break into words, then glue words without '=' onto the previous value.
    let mut out: Vec<(String, Option<String>)> = Vec::new();
    let mut s = clean.as_str();
    while !s.is_empty() {
        s = s.trim_start();
        if s.is_empty() {
            break;
        }
        if s.starts_with('<') {
            let end = s.find('>').map(|i| i + 1).unwrap_or(s.len());
            out.push((s[1..end.saturating_sub(1).max(1)].to_string(), None));
            s = &s[end..];
            continue;
        }
        let end = s.find(|c: char| c.is_whitespace() || c == '<').unwrap_or(s.len());
        let word = &s[..end];
        s = &s[end..];
        if let Some(eq) = word.find('=') {
            out.push((word[..eq].to_string(), Some(word[eq + 1..].to_string())));
        } else if let Some((_, Some(v))) = out.last_mut() {
            // A path with spaces: keep it on the value (only sample= takes free text).
            v.push(' ');
            v.push_str(word);
        }
    }
    out
}

/// Expands `#define $NAME value` lines.
fn defines(text: &str) -> String {
    let mut defs: Vec<(String, String)> = Vec::new();
    let mut out = String::new();
    for line in text.lines() {
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix("#define") {
            let mut parts = rest.split_whitespace();
            if let (Some(k), Some(v)) = (parts.next(), parts.next()) {
                defs.push((k.to_string(), v.to_string()));
            }
            continue;
        }
        let mut l = line.to_string();
        // Longest names first, so $A doesn't eat $AB.
        let mut sorted = defs.clone();
        sorted.sort_by_key(|d| std::cmp::Reverse(d.0.len()));
        for (k, v) in &sorted {
            l = l.replace(k.as_str(), v);
        }
        out.push_str(&l);
        out.push('\n');
    }
    out
}

const KEPT: &[&str] = &[
    "sample",
    "key",
    "lokey",
    "hikey",
    "lovel",
    "hivel",
    "pitch_keycenter",
    "pitch_keytrack",
    "tune",
    "transpose",
    "volume",
    "amp_veltrack",
    "ampeg_release",
    "trigger",
    "rt_decay",
    "lorand",
    "hirand",
    "group",
    "off_by",
    "default_path",
    "loop_mode",
    "loopmode",
    "loop_start",
    "loopstart",
    "loop_end",
    "loopend",
];

fn region_from(ops: &BTreeMap<String, String>, base: &Path) -> Option<Region> {
    let sample = ops.get("sample")?;
    let default_path = ops.get("default_path").map(|s| s.replace('\\', "/")).unwrap_or_default();
    let rel = format!("{}{}", default_path, sample.replace('\\', "/"));
    let f = |k: &str, d: f32| ops.get(k).and_then(|v| v.parse::<f32>().ok()).unwrap_or(d);
    let key = ops.get("key").and_then(|v| note_number(v));
    let lokey = ops.get("lokey").and_then(|v| note_number(v)).or(key).unwrap_or(0);
    let hikey = ops.get("hikey").and_then(|v| note_number(v)).or(key).unwrap_or(127);
    let center = ops.get("pitch_keycenter").and_then(|v| note_number(v)).or(key).unwrap_or(60);
    let mut trigger = match ops.get("trigger").map(|s| s.as_str()) {
        Some("release") | Some("release_key") => Trigger::Release,
        _ => Trigger::Attack,
    };
    for (k, v) in ops {
        if let Some(cc) = k.strip_prefix("on_locc") {
            if let (Ok(cc), Ok(lo)) = (cc.parse::<u8>(), v.parse::<f32>()) {
                let hi = ops.get(&format!("on_hicc{cc}")).and_then(|h| h.parse::<f32>().ok()).unwrap_or(127.0);
                trigger = Trigger::Cc { cc, lo: lo as u8, hi: hi as u8 };
            }
        }
    }
    Some(Region {
        sample: base.join(rel),
        lokey,
        hikey,
        lovel: f("lovel", 0.0) as u8,
        hivel: f("hivel", 127.0) as u8,
        pitch_keycenter: center,
        pitch_keytrack: f("pitch_keytrack", 100.0),
        tune_cents: f("tune", 0.0) + f("transpose", 0.0) * 100.0,
        volume_db: f("volume", 0.0),
        amp_veltrack: f("amp_veltrack", 100.0),
        ampeg_release: f("ampeg_release", 0.001),
        trigger,
        rt_decay: f("rt_decay", 0.0),
        lorand: f("lorand", 0.0),
        hirand: f("hirand", 1.0),
        group: f("group", 0.0) as i32,
        off_by: f("off_by", 0.0) as i32,
        loop_mode: match ops.get("loop_mode").map(|s| s.as_str()) {
            Some("one_shot") => LoopMode::OneShot,
            Some("loop_continuous") => LoopMode::Continuous,
            Some("loop_sustain") => LoopMode::Sustain,
            _ => LoopMode::NoLoop,
        },
        loop_start: f("loop_start", 0.0).max(0.0) as u32,
        loop_end: f("loop_end", 0.0).max(0.0) as u32,
    })
}

/// Parses SFZ text. `base` is the folder sample paths are relative to (the .sfz file's folder).
pub fn parse(text: &str, base: &Path) -> Instrument {
    let text = defines(text);
    let mut inst = Instrument::default();
    // Opcodes set by each level: control, global, master, group, region.
    let mut levels: [BTreeMap<String, String>; 5] = Default::default();
    let mut current = 4usize;
    let mut open_region = false;
    let flush = |levels: &[BTreeMap<String, String>; 5], inst: &mut Instrument| {
        let mut ops = BTreeMap::new();
        for l in levels.iter() {
            for (k, v) in l {
                ops.insert(k.clone(), v.clone());
            }
        }
        if let Some(r) = region_from(&ops, base) {
            inst.regions.push(r);
        }
    };
    for (name, value) in tokens(&text) {
        match value {
            None => {
                if open_region {
                    flush(&levels, &mut inst);
                }
                current = match name.as_str() {
                    "control" => 0,
                    "global" => 1,
                    "master" => 2,
                    "group" => 3,
                    "region" => 4,
                    _ => 5,
                };
                if current < 5 {
                    for l in levels.iter_mut().skip(current) {
                        l.clear();
                    }
                }
                open_region = current == 4;
            }
            Some(v) => {
                if current >= 5 {
                    continue;
                }
                let kept = KEPT.contains(&name.as_str()) || name.starts_with("on_locc") || name.starts_with("on_hicc");
                if !kept {
                    *inst.ignored.entry(name.clone()).or_default() += 1;
                }
                // SFZ v1 spellings of the loop opcodes, so a region's own value wins over its group's.
                let name = match name.as_str() {
                    "loopmode" => "loop_mode".to_string(),
                    "loopstart" => "loop_start".to_string(),
                    "loopend" => "loop_end".to_string(),
                    _ => name,
                };
                levels[current].insert(name, v);
            }
        }
    }
    if open_region {
        flush(&levels, &mut inst);
    }
    inst
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_inherit_and_paths_are_resolved() {
        let text = r#"
// a comment
#define $VEL 73
<control> default_path=Samples\
<group> amp_veltrack=$VEL ampeg_release=1
<region> sample=A0v1.wav lokey=21 hikey=22 lovel=1 hivel=26 pitch_keycenter=21
<region> sample=My Piano C4.wav key=c4 // spaces in the name
<group> trigger=release volume=-4 rt_decay=6
<region> sample=rel1.wav lokey=21 hikey=21 pitch_keytrack=0
<group> group=1 off_by=2 lokey=-1 hikey=-1 on_locc64=126 on_hicc64=127 volume=-20
<region> sample=pedalD1.wav lorand=0 hirand=0.5 amp_velcurve_1=0.3
"#;
        let inst = parse(text, Path::new("/kits/grand"));
        assert_eq!(inst.regions.len(), 4);
        let a = &inst.regions[0];
        assert_eq!(a.sample, PathBuf::from("/kits/grand/Samples/A0v1.wav"));
        assert_eq!((a.lokey, a.hikey, a.lovel, a.hivel, a.pitch_keycenter), (21, 22, 1, 26, 21));
        assert_eq!((a.amp_veltrack, a.ampeg_release), (73.0, 1.0));
        let b = &inst.regions[1];
        assert_eq!(b.sample, PathBuf::from("/kits/grand/Samples/My Piano C4.wav"));
        assert_eq!((b.lokey, b.hikey, b.pitch_keycenter), (60, 60, 60));
        let r = &inst.regions[2];
        assert_eq!(r.trigger, Trigger::Release);
        assert_eq!((r.volume_db, r.rt_decay, r.pitch_keytrack, r.amp_veltrack), (-4.0, 6.0, 0.0, 100.0));
        let p = &inst.regions[3];
        assert_eq!(p.trigger, Trigger::Cc { cc: 64, lo: 126, hi: 127 });
        assert_eq!((p.group, p.off_by, p.hirand), (1, 2, 0.5));
        assert_eq!(inst.ignored.get("amp_velcurve_1"), Some(&1));
    }

    #[test]
    fn loops_are_read() {
        let text = "<group> loop_mode=loop_sustain\n<region> sample=a.wav loop_start=100 loop_end=4999\n<region> sample=b.wav loopmode=one_shot";
        let inst = parse(text, Path::new("/k"));
        let a = &inst.regions[0];
        assert_eq!((a.loop_mode, a.loop_start, a.loop_end), (LoopMode::Sustain, 100, 4999));
        assert_eq!(a.looped(10_000), Some((100, 5000)));
        assert_eq!(a.looped(3000), Some((100, 3000)));
        assert_eq!(inst.regions[1].loop_mode, LoopMode::OneShot);
        assert_eq!(inst.regions[1].looped(10_000), None);
    }

    #[test]
    fn note_names() {
        assert_eq!(note_number("c4"), Some(60));
        assert_eq!(note_number("A0"), Some(21));
        assert_eq!(note_number("d#6"), Some(87));
        assert_eq!(note_number("eb6"), Some(87));
        assert_eq!(note_number("c-1"), Some(0));
    }
}
