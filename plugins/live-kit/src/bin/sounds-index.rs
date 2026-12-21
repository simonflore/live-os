// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Builds the sound catalog Live OS ships (`plugins/live-kit/catalog/sounds.json`, also served by
//! the site) from open sample sets, so the MPC never has to index thousands of files itself.
//!
//! `sounds-index out.json` reads VCSL's instrument list as smpldsnds publishes it, keeps the
//! instruments whose file names say their notes, and for each: a name, category and tags from its
//! folder, the download size (asked of the server), a preview (one middle note, as M4A) and the
//! octave its names are off by, measured from one sample's pitch. Needs `curl`.
//!
//! `sounds-index --vsco tree.txt out.json` does the same for VSCO 2 CE (strings, brass, woodwinds,
//! a few mallets) from its file list (`git ls-tree -r --name-only HEAD` of a clone): each folder
//! of note-named files is a kit with its files listed, one take per note and dynamic for held
//! sounds and two for short ones. Its previews are the middle note's WAV.
//!
//! Ours (2026-12-20). Run on a computer with a network, then commit the file.

use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

use live_kit::automap;
use live_kit::catalog::{encode_url, Catalog, CatalogKit};
use live_kit::pack::read_wav;

const LIST: &str = "https://smpldsnds.github.io/sgossner-vcsl/instruments.json";
const FILES: &str = "https://smpldsnds.github.io/sgossner-vcsl/";
const RAW: &str = "https://raw.githubusercontent.com/sgossner/VCSL/master/";
const CREDIT: &str = "VCSL, Versilian Studios (CC0)";
const VSCO_RAW: &str = "https://raw.githubusercontent.com/sgossner/VSCO-2-CE/master/";
const VSCO_CREDIT: &str = "VSCO 2 CE, Versilian Studios (CC0)";
/// VSCO 2 CE folders worth a kit: orchestral sections, solo strings, brass, woodwinds, mallets.
const VSCO_KEEP: &[&str] = &["Strings/", "Brass/", "Woodwinds/", "Percussion/Glock", "Percussion/Marimba", "Percussion/Xylo"];
/// VSCO 2 CE folders whose file names are in standard octaves (middle C = C4). The rest are named
/// an octave low. Seen 2026-12-20: pitch of each kit's middle note (autocorrelation), checked
/// against the instruments' real ranges (a flute named from C3, a cello from C1).
const VSCO_NAMED_RIGHT: &[&str] = &["Strings/Harp", "Strings/Solo Violin/Arco Vib", "Strings/Solo Violin/Pizz"];
/// Effects rather than notes.
const VSCO_SKIP: &[&str] = &["OldTrombone/Buzz", "OldTrombone/Fall"];
/// Biggest download a kit may be.
const MAX_BYTES: u64 = 300_000_000;

/// VCSL sets whose file names are in standard octaves (middle C = C4). Seen 2026-12-20: FFT of
/// rendered notes (FM Piano, Concert Harp); Steinway B measured so by both checks.
const NAMED_RIGHT: &[&str] = &["Electrophones/TX81Z/FM Piano", "Chordophones/Composite Chordophones/Concert Harp", "Chordophones/Zithers/Grand Piano, Steinway B"];

fn curl(url: &str) -> Result<Vec<u8>, String> {
    let out = Command::new("curl").args(["-sfL", "--retry", "3", "--max-time", "120", &encode_url(url)]).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(format!("{url}: curl {}", out.status))
    }
}

/// The bytes the server says each address holds, summed (HEAD requests, 40 at a time).
fn total_bytes(urls: &[String]) -> u64 {
    let mut total = 0;
    for chunk in urls.chunks(40) {
        let mut cmd = Command::new("curl");
        cmd.args(["-sIL", "--max-time", "120"]);
        for u in chunk {
            cmd.arg(encode_url(u));
        }
        if let Ok(out) = cmd.output() {
            let text = String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
            // After redirects, the last length of each response counts: sum the lengths of 200s.
            let mut status_ok = false;
            for line in text.lines() {
                if line.starts_with("http/") {
                    status_ok = line.contains(" 200");
                } else if let Some(v) = line.strip_prefix("content-length:") {
                    if status_ok {
                        total += v.trim().parse::<u64>().unwrap_or(0);
                    }
                }
            }
        }
    }
    total
}

/// A level in dB of frequency `f` in `x` (Goertzel, Hann window).
fn level(x: &[f32], rate: u32, f: f32) -> f32 {
    let n = x.len();
    let w = std::f32::consts::TAU * f / rate as f32;
    let c = 2.0 * w.cos();
    let (mut s1, mut s2) = (0.0f32, 0.0f32);
    for (i, v) in x.iter().enumerate() {
        let hann = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos();
        let s0 = v * hann + c * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    let p = s1 * s1 + s2 * s2 - c * s1 * s2;
    10.0 * p.max(1e-20).log10()
}

/// The loudest level within 3% of `f` (tuning, vibrato).
fn near(x: &[f32], rate: u32, f: f32) -> f32 {
    (-3..=3).map(|d| level(x, rate, f * (1.0 + d as f32 * 0.01))).fold(f32::MIN, f32::max)
}

/// How many octaves the names are off by: the lowest of the named note's octaves (-1..+2) that
/// the recording holds real energy at (within 45 dB of the loudest of them) is the note it plays.
/// An octave below the real one is empty; partials above it are not the note.
fn octave_offset_of(x: &[f32], rate: u32, note: i32) -> Option<i32> {
    let named = 440.0 * 2f32.powf((note as f32 - 69.0) / 12.0);
    let nyq = rate as f32 / 2.0 * 0.9;
    let levels: Vec<(i32, f32)> = (-1..=2).map(|k| (k, named * 2f32.powi(k))).filter(|(_, f)| *f > 20.0 && *f < nyq).map(|(k, f)| (k, near(x, rate, f))).collect();
    let top = levels.iter().map(|l| l.1).fold(f32::MIN, f32::max);
    levels.iter().find(|l| l.1 >= top - 45.0).map(|l| l.0)
}

fn title(word: &str) -> String {
    word.replace(['-', '_'], " ")
}

/// A name, category, tags and whether it holds (gets a loop), from its folder in VCSL.
fn describe(path: &str) -> (String, String, Vec<String>, bool) {
    let parts: Vec<&str> = path.split('/').collect();
    let family = parts.first().copied().unwrap_or("");
    let class = parts.get(1).copied().unwrap_or("");
    let inst = parts.get(2).copied().unwrap_or("");
    let rest: Vec<&str> = parts.iter().skip(3).copied().filter(|p| !matches!(*p, "Sustains" | "Sus" | "Sustain")).collect();
    let mut name = title(inst);
    if !rest.is_empty() {
        name = format!("{name} ({})", rest.iter().map(|r| title(r)).collect::<Vec<_>>().join(", "));
    }
    let low = path.to_ascii_lowercase();
    let has = |w: &[&str]| w.iter().any(|x| low.contains(x));
    // The articulation folders decide before the instrument's name does: "Psaltery, Bowed and
    // Plucked (Pluck)" is plucked.
    let short = rest.iter().any(|r| ["pluck", "spiccato", "staccato", "stac", "pizz"].iter().any(|w| r.to_ascii_lowercase().contains(w)));
    let category = if has(&["organ"]) {
        "Organ"
    } else if has(&["piano", "harpsichord", "tx81z", "clavi"]) {
        "Keys"
    } else if short && has(&["bowed", "psaltery"]) {
        "Plucked"
    } else if has(&["bowed", "longbow", "wine glasses"]) {
        "Pad"
    } else if has(&["harp", "strumstick", "dan tranh", "psaltery", "pluck"]) {
        "Plucked"
    } else if has(&["kalimba", "mbira", "nyunga"]) {
        "Mallets"
    } else if family == "Aerophones" {
        "Winds"
    } else if has(&["vibraphone", "marimba", "xylophone", "glockenspiel", "balafon", "tubular", "chimes", "hand bells", "bells", "slit drum"]) {
        "Mallets"
    } else {
        "Percussion"
    };
    let held = matches!(category, "Organ" | "Pad" | "Winds") && !short;
    let mut tags = vec![title(family), title(class)];
    for r in &rest {
        tags.push(title(r));
    }
    if held {
        tags.push("held".into());
    }
    tags.retain(|t| !t.is_empty());
    (name, category.to_string(), tags, held)
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.to_ascii_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

const NOTES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

fn note_name(n: i32) -> String {
    format!("{}{}", NOTES[n.rem_euclid(12) as usize], n / 12 - 1)
}

/// Where a set's files come from and how its kits are credited.
struct Source {
    /// The folder every kit's files sit under.
    raw: &'static str,
    name: &'static str,
    credit: &'static str,
    /// What kit ids start with ("vcsl").
    id: &'static str,
    /// Folders whose file names are in standard octaves (middle C = C4); the rest are an octave
    /// low.
    named_right: &'static [&'static str],
}

const VCSL: Source = Source { raw: RAW, name: "VCSL", credit: CREDIT, id: "vcsl", named_right: NAMED_RIGHT };
const VSCO: Source = Source { raw: VSCO_RAW, name: "VSCO 2 CE", credit: VSCO_CREDIT, id: "vsco2", named_right: VSCO_NAMED_RIGHT };

/// What a kit's folder says about it: name, category, tags, whether it holds.
type Described = (String, String, Vec<String>, bool);

/// A kit from `folder` of `src` with the notes `named` (file names as `files` lists them, or a
/// `list` address): checks pitch and size, and picks the middle note's loudest take as preview
/// (`preview`: its address from the file's name, when not the file itself).
fn finish(src: &Source, folder: &str, named: &[automap::Named], files: Vec<String>, list: Option<String>, preview: impl Fn(&str) -> String, (name, category, tags, held): Described) -> Result<CatalogKit, String> {
    let mut notes: Vec<i32> = named.iter().map(|n| n.note).collect();
    notes.sort_unstable();
    notes.dedup();
    if notes.len() < 3 {
        return Err(format!("{} notes named", notes.len()));
    }
    // The middle note, loudest take: the preview and the pitch check.
    let mid = notes[notes.len() / 2];
    let pick = named.iter().filter(|n| n.note == mid).max_by_key(|n| n.dynamic).ok_or("no middle note")?;
    let pick = pick.path.to_string_lossy().into_owned();
    let wav = curl(&format!("{}{folder}/{pick}", src.raw))?;
    let tmp = std::env::temp_dir().join(format!("sounds-index-{}-{}.wav", src.id, slug(folder)));
    std::fs::write(&tmp, &wav).map_err(|e| e.to_string())?;
    let audio = read_wav(&tmp).map_err(|e| e.to_string());
    let _ = std::fs::remove_file(&tmp);
    let audio = audio?;
    let ch = &audio.chans[0];
    let (s, e) = ((audio.rate as usize / 10).min(ch.len()), (audio.rate as usize * 6 / 10).min(ch.len()));
    // Sets checked by ear and spectrum that are named right are listed; the measurement only
    // warns (noise, tremolo, sub-octave organ stops and bells fool it).
    let offset = if src.named_right.iter().any(|p| folder.starts_with(p)) { 0 } else { 1 };
    if let Some(m) = octave_offset_of(&ch[s..e], audio.rate, mid).filter(|m| *m != offset) {
        eprintln!("? {folder}: sounds like octave {m:+}, kept {offset:+}");
    }
    let names: Vec<String> = if files.is_empty() { named.iter().map(|n| n.path.to_string_lossy().into_owned()).collect() } else { files.clone() };
    let urls: Vec<String> = names.iter().map(|n| format!("{}{folder}/{n}", src.raw)).collect();
    let bytes = total_bytes(&urls);
    // Packing holds a whole kit in memory on the MPC: the very largest sets wait for streaming
    // installs (and suit Live Piano better).
    if bytes > MAX_BYTES {
        return Err(format!("{} MB is more than the MPC packs at once", bytes / 1_000_000));
    }
    Ok(CatalogKit {
        id: format!("{}/{}", src.id, slug(folder)),
        name,
        category,
        kind: String::new(),
        tags,
        preview: Some(preview(&pick)),
        source: src.name.into(),
        samples: urls.len() as u32,
        range: format!("{}-{}", note_name(notes[0] + offset * 12), note_name(notes[notes.len() - 1] + offset * 12)),
        credit: src.credit.into(),
        licence: "CC0-1.0".into(),
        mb: ((bytes as f64 / 1e6) * 10.0).round() as f32 / 10.0,
        base: Some(format!("{}{folder}/", src.raw)),
        files,
        list,
        octave_offset: offset,
        auto_loop: held,
        ext: "wav".into(),
        ..Default::default()
    })
}

/// One VCSL instrument folder as a catalog kit, or why not.
fn index(path: &str) -> Result<CatalogKit, String> {
    let low = path.to_ascii_lowercase();
    if ["releases", "/rel", "legacy", "/fx", "gliss", "nosus", "pedal/off"].iter().any(|w| low.contains(w)) {
        return Err("release, legacy or effect samples".into());
    }
    let names: Vec<String> = serde_json::from_slice(&curl(&format!("{FILES}{path}/files.json"))?).map_err(|e| e.to_string())?;
    let named: Vec<automap::Named> = names.iter().filter_map(|n| automap::read_name(Path::new(&format!("{n}.wav")), 0)).collect();
    // smpldsnds keeps an M4A of every file beside its list.
    let preview = |file: &str| format!("{FILES}{path}/{}.m4a", file.trim_end_matches(".wav"));
    finish(&VCSL, path, &named, Vec::new(), Some(format!("{FILES}{path}/files.json")), preview, describe(path))
}

/// A VSCO articulation folder's words, read out.
fn articulation(word: &str) -> (&'static str, bool) {
    match word.to_ascii_lowercase().as_str() {
        "pizz" | "pizzt" => ("Pizzicato", false),
        "spic" => ("Spiccato", false),
        "stac" | "stacc" => ("Staccato", false),
        "short" => ("Short", false),
        "trem" => ("Tremolo", true),
        "susvib" | "arco vib" => ("Vibrato", true),
        "vib" | "vibrato" => ("Vibrato", true),
        "expvib" => ("Expressive", true),
        "susnv" | "sus" | "sustain" | "suslong" => ("", true),
        "mute" => ("Muted", true),
        "harmonm-sus" => ("Harmon Mute", true),
        "straightm-sus" => ("Straight Mute", true),
        _ => ("", false),
    }
}

/// A name, category, tags and whether it holds, from a VSCO 2 CE folder.
fn describe_vsco(folder: &str) -> (String, String, Vec<String>, bool) {
    let parts: Vec<&str> = folder.split('/').collect();
    let family = parts[0];
    let inst = match parts.get(1).copied().unwrap_or("") {
        "OldTrombone" => "Old Trombone",
        // VCSL has a marimba and a glockenspiel of its own: a kit's name is its file's name.
        "Glock" => "Orchestral Glockenspiel",
        "Marimba" => "Orchestral Marimba",
        "Xylo" => "Orchestral Xylophone",
        other => other,
    };
    let (art, held) = parts.get(2).map(|a| articulation(a)).unwrap_or(("", false));
    let held = held || (family != "Percussion" && parts.len() == 2 && inst != "Harp");
    let name = if art.is_empty() { inst.to_string() } else { format!("{inst} ({art})") };
    let category = match family {
        "Strings" if inst == "Harp" => "Plucked",
        "Strings" => "Strings",
        "Brass" => "Brass",
        "Woodwinds" => "Winds",
        _ => "Mallets",
    };
    let mut tags = vec!["Orchestral".to_string(), family.to_string()];
    if inst.contains("Section") {
        tags.push("Ensemble".into());
    } else if family == "Strings" || family == "Brass" || family == "Woodwinds" {
        tags.push("Solo".into());
    }
    if !art.is_empty() {
        tags.push(art.into());
    }
    if held {
        tags.push("held".into());
    }
    (name, category.to_string(), tags, held)
}

/// One VSCO 2 CE folder (its files' names) as a catalog kit, or why not.
fn index_vsco(folder: &str, names: &[String]) -> Result<CatalogKit, String> {
    let described = describe_vsco(folder);
    // The names are read as they are; the octave is added when the kit is packed.
    let mut named: Vec<automap::Named> = names.iter().filter_map(|n| automap::read_name(Path::new(n), 0)).collect();
    // Takes of one note and dynamic alternate when played: short sounds keep two, held ones one.
    named.sort_by(|a, b| (a.note, a.dynamic, &a.path).cmp(&(b.note, b.dynamic, &b.path)));
    let takes = if described.3 { 1 } else { 2 };
    let mut kept: Vec<automap::Named> = Vec::new();
    for n in named {
        if kept.iter().filter(|k| k.note == n.note && k.dynamic == n.dynamic).count() < takes {
            kept.push(n);
        }
    }
    let files = kept.iter().map(|n| n.path.to_string_lossy().into_owned()).collect();
    finish(&VSCO, folder, &kept, files, None, |file| format!("{VSCO_RAW}{folder}/{file}"), described)
}

/// Runs `job` on each item, 8 at a time, keeping the ones that worked in the items' order.
fn run_all<T: Send + Clone + 'static>(items: Vec<T>, label: fn(&T) -> String, job: fn(&T) -> Result<CatalogKit, String>) -> Vec<CatalogKit> {
    let todo = Arc::new(Mutex::new(items.iter().cloned().enumerate().collect::<Vec<_>>()));
    let done = Arc::new(Mutex::new(Vec::new()));
    let workers: Vec<_> = (0..8)
        .map(|_| {
            let (todo, done) = (Arc::clone(&todo), Arc::clone(&done));
            std::thread::spawn(move || loop {
                let Some((i, item)) = todo.lock().unwrap().pop() else { break };
                let got = job(&item);
                match &got {
                    Ok(k) => eprintln!("+ {} [{}] {} files, {} MB", k.name, k.category, k.samples, k.mb),
                    Err(e) => eprintln!("- {}: {e}", label(&item)),
                }
                done.lock().unwrap().push((i, got));
            })
        })
        .collect();
    for w in workers {
        let _ = w.join();
    }
    let mut kits: Vec<(usize, CatalogKit)> = done.lock().unwrap().drain(..).filter_map(|(i, r)| r.ok().map(|k| (i, k))).collect();
    kits.sort_by_key(|(i, _)| *i);
    kits.into_iter().map(|(_, k)| k).collect()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--vsco") {
        let (tree, out) = (args.get(1).expect("sounds-index --vsco tree.txt out.json"), args.get(2).expect("sounds-index --vsco tree.txt out.json"));
        let text = std::fs::read_to_string(tree).expect("the file list");
        let mut folders: Vec<(String, Vec<String>)> = Vec::new();
        for line in text.lines().filter(|l| l.to_ascii_lowercase().ends_with(".wav")) {
            let Some((folder, file)) = line.rsplit_once('/') else { continue };
            if !VSCO_KEEP.iter().any(|k| folder.starts_with(k.trim_end_matches('/'))) || VSCO_SKIP.iter().any(|k| folder.contains(k)) {
                continue;
            }
            match folders.iter_mut().find(|(f, _)| f == folder) {
                Some((_, files)) => files.push(file.to_string()),
                None => folders.push((folder.to_string(), vec![file.to_string()])),
            }
        }
        let kits = run_all(folders, |f| f.0.clone(), |f| index_vsco(&f.0, &f.1));
        eprintln!("{} kits", kits.len());
        let cat = Catalog { version: 2, kits };
        std::fs::write(out, serde_json::to_string_pretty(&cat).unwrap() + "\n").expect("write the catalog");
        return;
    }
    let out = args.first().expect("sounds-index out.json");
    let paths: Vec<String> = serde_json::from_slice(&curl(LIST).expect("the instrument list")).expect("a JSON list");
    let kits = run_all(paths, |p| p.clone(), |p| index(p));
    let cat = Catalog { version: 2, kits };
    eprintln!("{} kits", cat.kits.len());
    std::fs::write(out, serde_json::to_string_pretty(&cat).unwrap() + "\n").expect("write the catalog");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_octave_is_heard() {
        // A tone at 220 Hz with odd and even harmonics, named A2 (45), A3 (57) and A1 (33).
        let x: Vec<f32> = (0..24000)
            .map(|i| (1..6).map(|h| (i as f32 / 48000.0 * 220.0 * h as f32 * std::f32::consts::TAU).sin() / h as f32).sum())
            .collect();
        assert_eq!(octave_offset_of(&x, 48000, 57), Some(0));
        assert_eq!(octave_offset_of(&x, 48000, 45), Some(1));
        assert_eq!(octave_offset_of(&x, 48000, 69), Some(-1));
    }

    #[test]
    fn vsco_folders_name_kits() {
        let (n, c, t, held) = describe_vsco("Strings/Violin Section/susVib");
        assert_eq!((n.as_str(), c.as_str(), held), ("Violin Section (Vibrato)", "Strings", true));
        assert!(t.contains(&"Ensemble".to_string()));
        let (n, c, _, held) = describe_vsco("Brass/Trumpet/stac");
        assert_eq!((n.as_str(), c.as_str(), held), ("Trumpet (Staccato)", "Brass", false));
        let (n, c, _, held) = describe_vsco("Strings/Harp");
        assert_eq!((n.as_str(), c.as_str(), held), ("Harp", "Plucked", false));
        let (n, c, _, held) = describe_vsco("Woodwinds/Clarinet/susLong");
        assert_eq!((n.as_str(), c.as_str(), held), ("Clarinet", "Winds", true));
    }

    #[test]
    fn folders_name_kits() {
        let (n, c, _, held) = describe("Aerophones/Edge-blown Aerophones/Baroque Alto Recorder/Sustain");
        assert_eq!((n.as_str(), c.as_str(), held), ("Baroque Alto Recorder", "Winds", true));
        let (n, c, _, held) = describe("Chordophones/Zithers/Psaltery, Bowed and Plucked/Pluck");
        assert_eq!((n.as_str(), c.as_str(), held), ("Psaltery, Bowed and Plucked (Pluck)", "Plucked", false));
        let (_, c, _, held) = describe("Chordophones/Zithers/Psaltery, Bowed and Plucked/Bowed");
        assert_eq!((c.as_str(), held), ("Pad", true));
        let (n, c, _, _) = describe("Idiophones/Struck Idiophones/Vibraphone/Soft Mallets");
        assert_eq!((n.as_str(), c.as_str()), ("Vibraphone (Soft Mallets)", "Mallets"));
    }
}
