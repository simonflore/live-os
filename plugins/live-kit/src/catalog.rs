// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Kits to get: a catalog names open sample sets on the internet, and `install` turns one into a
//! `.lpk` beside the others. A kit comes from an SFZ file (its samples are fetched beside it) or
//! from a folder of samples whose names say their notes ([`crate::automap`]), listed in the
//! catalog or in a JSON list next to them (the shape smpldsnds publishes).
//!
//! The fetching itself is the caller's (`get`): the plugin passes an HTTP client, tests a map.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::automap;
use crate::pack::{convert, PackOptions};
use crate::sfz::{self, LoopMode};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Catalog {
    #[serde(default)]
    pub version: u32,
    pub kits: Vec<CatalogKit>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl CatalogKit {
    /// Its id, or its name when the catalog gives none.
    pub fn key(&self) -> &str {
        if self.id.is_empty() { &self.name } else { &self.id }
    }

    /// The plugin that plays it: "sampler" or "piano".
    pub fn plays_in(&self) -> &str {
        if self.kind == "piano" { "piano" } else { "sampler" }
    }
}

fn wav() -> String {
    "wav".into()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CatalogKit {
    /// What tells kits apart across catalogs ("vcsl/vibraphone-soft-mallets"); the name when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    pub name: String,
    pub category: String,
    /// Which plugin plays it: "sampler" (Live Sampler, the default) or "piano" (Live Piano).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    /// Words to find it by (family, articulation, mood).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// A short recording of one note (M4A, MP3, WAV or FLAC), to hear before getting it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    /// Where the samples come from, shown with it ("VCSL").
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// How many recorded notes, and the keys they span ("C2-C6").
    #[serde(default, skip_serializing_if = "is_zero")]
    pub samples: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub range: String,
    /// Shown with the kit: who made the samples and under which licence.
    #[serde(default)]
    pub credit: String,
    /// SPDX id of the samples' licence ("CC0-1.0", "CC-BY-4.0").
    #[serde(default)]
    pub licence: String,
    /// About how much is downloaded, in MB.
    #[serde(default)]
    pub mb: f32,
    /// An SFZ file's address; its samples are fetched from beside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sfz: Option<String>,
    /// The folder the samples are in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// The samples' file names in `base`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// A JSON list of the samples' names (without `ext`), when `files` is empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<String>,
    #[serde(default = "wav")]
    pub ext: String,
    /// Octaves to add to the notes names read as (sets where middle C is called C3: 1).
    #[serde(default)]
    pub octave_offset: i32,
    /// Sustained sounds without loops get one ([`crate::pack::bake_loop`]).
    #[serde(default)]
    pub auto_loop: bool,
    /// Longest a sample may run, in seconds; 0 keeps it whole.
    #[serde(default)]
    pub max_seconds: f32,
    /// Names containing one of these words are left out (`Releases`, `rr2`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skip: Vec<String>,
}

impl Catalog {
    pub fn parse(text: &str) -> io::Result<Catalog> {
        serde_json::from_str(text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))
    }
}

/// An address with the characters a path may not carry written as `%XX` (spaces, `#`, commas);
/// the scheme, host and slashes stay as they are, and what is already escaped is kept.
pub fn encode_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len() + 16);
    for b in url.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' | b'%' | b'(' | b')' | b'!' | b'\'' | b'*' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The file name a kit (or one of its samples) called `name` is kept under: no folders, nothing
/// hidden.
pub fn file_name(name: &str) -> String {
    name.chars().map(|c| if c.is_alphanumeric() || " -_.,()#&+".contains(c) { c } else { '_' }).collect::<String>().trim_start_matches('.').to_string()
}

fn join(base: &str, rel: &str) -> String {
    if base.ends_with('/') {
        format!("{base}{rel}")
    } else {
        format!("{base}/{rel}")
    }
}

fn bad(msg: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

/// Fetches kit `kit` with `get` (an address to its bytes) and packs it into `dir/<name>.lpk`,
/// telling `progress` how far it is (0..1). The downloads wait in `dir/.get-<name>-<run>/` and
/// are removed after, whether it worked or not.
pub fn install(kit: &CatalogKit, dir: &Path, get: &mut dyn FnMut(&str) -> io::Result<Vec<u8>>, progress: &mut dyn FnMut(f32)) -> io::Result<PathBuf> {
    let name = file_name(&kit.name);
    if name.is_empty() {
        return Err(bad("the kit has no name".into()));
    }
    // Two plugins getting the same kit at once each keep their own downloads.
    static RUN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let run = format!("{}-{}", std::process::id(), RUN.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let tmp = dir.join(format!(".get-{name}-{run}"));
    std::fs::create_dir_all(&tmp)?;
    let result = fetch_and_pack(kit, &name, &run, dir, &tmp, get, progress);
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

fn fetch_and_pack(kit: &CatalogKit, name: &str, run: &str, dir: &Path, tmp: &Path, get: &mut dyn FnMut(&str) -> io::Result<Vec<u8>>, progress: &mut dyn FnMut(f32)) -> io::Result<PathBuf> {
    let skip = |s: &str| kit.skip.iter().any(|w| s.contains(w.as_str()));
    let inst = if let Some(sfz_url) = &kit.sfz {
        let text = String::from_utf8_lossy(&get(&encode_url(sfz_url))?).into_owned();
        let mut inst = sfz::parse(&text, tmp);
        inst.regions.retain(|r| !skip(&r.sample.to_string_lossy()));
        let folder = &sfz_url[..sfz_url.rfind('/').map_or(0, |i| i + 1)];
        let mut wanted: Vec<PathBuf> = inst.regions.iter().map(|r| r.sample.clone()).collect();
        wanted.sort();
        wanted.dedup();
        for (k, path) in wanted.iter().enumerate() {
            let rel = path.strip_prefix(tmp).map_err(|_| bad(format!("{} is outside the kit", path.display())))?;
            if rel.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
                return Err(bad(format!("{} climbs out of the kit", rel.display())));
            }
            let bytes = get(&encode_url(&join(folder, &rel.to_string_lossy())))?;
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(path, bytes)?;
            progress(0.9 * (k + 1) as f32 / wanted.len() as f32);
        }
        inst
    } else {
        let base = kit.base.as_deref().ok_or_else(|| bad(format!("{}: no sfz and no base", kit.name)))?;
        let names: Vec<String> = if !kit.files.is_empty() {
            kit.files.clone()
        } else if let Some(list) = &kit.list {
            let v: Vec<String> = serde_json::from_slice(&get(&encode_url(list))?).map_err(|e| bad(format!("{list}: {e}")))?;
            v.into_iter().map(|n| if kit.ext.is_empty() { n } else { format!("{n}.{}", kit.ext) }).collect()
        } else {
            return Err(bad(format!("{}: no files", kit.name)));
        };
        let mut named = Vec::new();
        let wanted: Vec<&String> = names.iter().filter(|n| !skip(n)).collect();
        for (k, n) in wanted.iter().enumerate() {
            let file = file_name(n);
            let path = tmp.join(&file);
            let Some(nm) = automap::read_name(&path, kit.octave_offset) else { continue };
            std::fs::write(&path, get(&encode_url(&join(base, n)))?)?;
            named.push(nm);
            progress(0.9 * (k + 1) as f32 / wanted.len() as f32);
        }
        if named.is_empty() {
            return Err(bad(format!("{}: no file names a note", kit.name)));
        }
        automap::layout(&named, LoopMode::NoLoop)
    };
    if inst.regions.is_empty() {
        return Err(bad(format!("{}: nothing to play", kit.name)));
    }
    let opts = PackOptions {
        name: kit.name.clone(),
        credit: kit.credit.clone(),
        category: kit.category.clone(),
        max_seconds: kit.max_seconds,
        auto_loop: kit.auto_loop,
        keep_no_loop: false,
        normalize_db: -16.0,
        ..PackOptions::default()
    };
    let part = dir.join(format!(".{name}-{run}.lpk.part"));
    if let Err(e) = convert(&inst, &part, &opts) {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    let out = dir.join(format!("{name}.lpk"));
    std::fs::rename(&part, &out)?;
    progress(1.0);
    Ok(out)
}

/// Most one download may be: a kit's biggest samples are a few tens of MB.
pub const MAX_FILE: u64 = 512 << 20;

/// An HTTPS GET into memory (redirects followed), for [`install`].
#[cfg(feature = "fetch")]
pub fn http_get(url: &str) -> io::Result<Vec<u8>> {
    http_get_while(url, &|| true)
}

/// [`http_get`] that gives up as soon as `keep_on` says no (checked between chunks, and the
/// network may stay silent for at most 20 s), so a closing plugin is not kept waiting.
#[cfg(feature = "fetch")]
pub fn http_get_while(url: &str, keep_on: &dyn Fn() -> bool) -> io::Result<Vec<u8>> {
    use std::io::Read;
    // One agent for every get: a kit's files come from one server, over connections kept open.
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    let agent = AGENT.get_or_init(|| {
        ureq::AgentBuilder::new()
            .timeout_connect(std::time::Duration::from_secs(15))
            .timeout_read(std::time::Duration::from_secs(20))
            .user_agent(concat!("live-os-kits/", env!("CARGO_PKG_VERSION")))
            .build()
    });
    let resp = agent.get(url).call().map_err(|e| match e {
        ureq::Error::Status(code, _) => io::Error::new(io::ErrorKind::NotFound, format!("{url}: the server answered {code}")),
        ureq::Error::Transport(t) => io::Error::new(io::ErrorKind::ConnectionRefused, format!("{url}: no connection ({})", t.kind())),
    })?;
    // A secure address stays secure: no redirect down to plain http.
    if url.starts_with("https://") && !resp.get_url().starts_with("https://") {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{url}: redirected off https")));
    }
    let mut out = Vec::new();
    let mut r = resp.into_reader();
    let mut buf = vec![0u8; 64 << 10];
    loop {
        if !keep_on() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
        }
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
        if out.len() as u64 > MAX_FILE {
            return Err(bad(format!("{url} is too big")));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn wav(hz: f32, secs: f32) -> Vec<u8> {
        let rate = 44100u32;
        let n = (secs * rate as f32) as usize;
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + n as u32 * 2).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * 2).to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&(n as u32 * 2).to_le_bytes());
        for i in 0..n {
            let s = ((std::f32::consts::TAU * hz * i as f32 / rate as f32).sin() * 8000.0) as i16;
            b.extend_from_slice(&s.to_le_bytes());
        }
        b
    }

    #[test]
    fn addresses_are_escaped() {
        assert_eq!(encode_url("https://x.org/A b/Psaltery, Bowed/D#1_p.wav"), "https://x.org/A%20b/Psaltery%2C%20Bowed/D%231_p.wav");
        assert_eq!(encode_url("https://x.org/a%20b"), "https://x.org/a%20b");
    }

    #[test]
    fn a_kit_from_a_named_list_and_one_from_an_sfz() {
        let dir = std::env::temp_dir().join(format!("live-kit-catalog-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut web: HashMap<String, Vec<u8>> = HashMap::new();
        web.insert("https://s.org/Glass%20Pad/files.json".into(), br#"["gl_C3_p", "gl_C4_p", "gl_C4_rel"]"#.to_vec());
        web.insert("https://s.org/Glass%20Pad/gl_C3_p.wav".into(), wav(130.8, 2.0));
        web.insert("https://s.org/Glass%20Pad/gl_C4_p.wav".into(), wav(261.6, 2.0));
        web.insert("https://k.org/kit/organ.sfz".into(), b"<region> sample=Samples/C one.wav key=60 loop_mode=loop_continuous loop_start=100 loop_end=40000".to_vec());
        web.insert("https://k.org/kit/Samples/C%20one.wav".into(), wav(261.6, 1.0));
        let mut get = |u: &str| web.get(u).cloned().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, u.to_string()));
        let cat = Catalog::parse(
            r#"{"version":1,"kits":[
              {"name":"Glass Pad","category":"Pad","credit":"test","base":"https://s.org/Glass Pad/","list":"https://s.org/Glass Pad/files.json","skip":["rel"],"auto_loop":true},
              {"name":"Organ","category":"Organ","sfz":"https://k.org/kit/organ.sfz"}]}"#,
        )
        .unwrap();
        let mut last = 0.0;
        let pad = install(&cat.kits[0], &dir, &mut get, &mut |p| last = p).unwrap();
        assert_eq!(last, 1.0);
        let m = crate::pack::Pack::peek(&pad).unwrap();
        assert_eq!((m.samples.len(), m.regions.len(), m.category.as_str()), (2, 2, "Pad"));
        assert_eq!(m.regions[0].region.loop_mode, LoopMode::Sustain, "auto loop on a 2 s sample");
        // A sine at -12.2 dBFS peak is -15.2 dBFS RMS, struck at velocity 100 (2.1 dB down by
        // velocity): raised 1.3 dB to sit at -16.
        let gain = m.regions[0].region.volume_db;
        assert!((gain - 1.3).abs() < 0.1, "{gain}");
        let organ = install(&cat.kits[1], &dir, &mut get, &mut |_| {}).unwrap();
        let m = crate::pack::Pack::peek(&organ).unwrap();
        assert_eq!(m.regions[0].region.loop_end, 40000);
        let left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with('.')).collect();
        assert!(left.is_empty(), "downloads cleaned up: {left:?}");
        // A missing file fails the install and leaves nothing behind.
        let gone = CatalogKit { name: "Gone".into(), base: Some("https://s.org/x/".into()), files: vec!["a_C4.wav".into()], ..Default::default() };
        assert!(install(&gone, &dir, &mut get, &mut |_| {}).is_err());
        let left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with('.') || n.starts_with("Gone")).collect();
        assert!(left.is_empty(), "nothing left: {left:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
