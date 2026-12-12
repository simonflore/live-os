// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The library on `/storage/mpc-live-os/samples/`: one folder per sample with the original file
//! (`source.<ext>`), the audio at the engine's rate (`audio.wav`, 24-bit) and `sample.json`.
//! Import copies, so nothing ever plays from a removable drive. Removed samples go to `trash/`.

use std::io::Write;
use std::path::{Component, Path, PathBuf};

use crate::meta::Sample;
use crate::{decode, tempo, wav, Audio, RATE};

pub const AUDIO: &str = "audio.wav";
pub const META: &str = "sample.json";

#[derive(Debug, Clone)]
pub struct Library {
    pub root: PathBuf,
}

/// A folder name for `name`: letters and digits (lower case), the rest one dash.
pub fn slug(name: &str) -> String {
    let mut s = String::new();
    for c in name.trim().chars() {
        if c.is_alphanumeric() {
            s.extend(c.to_lowercase());
        } else if !s.ends_with('-') && !s.is_empty() {
            s.push('-');
        }
    }
    let s = s.trim_end_matches('-').to_string();
    if s.is_empty() { "sample".into() } else { s }
}

fn valid_id(id: &str) -> Result<&str, String> {
    if id.is_empty() || id.starts_with('.') || id == "trash" || id.contains('/') || id.contains('\\') || id.contains('\0') {
        return Err(format!("invalid sample id: {id:?}"));
    }
    let mut comps = Path::new(id).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) => Ok(id),
        _ => Err(format!("invalid sample id: {id:?}")),
    }
}

impl Library {
    pub fn new(root: impl Into<PathBuf>) -> Library {
        Library { root: root.into() }
    }

    /// The library beside the songs' sounds folder (`.../sounds` → `.../samples`).
    pub fn beside(sounds_dir: &Path) -> Library {
        Library::new(sounds_dir.with_file_name("samples"))
    }

    pub fn dir(&self, id: &str) -> Result<PathBuf, String> {
        Ok(self.root.join(valid_id(id)?))
    }

    /// Import a file: decode, resample to 44.1 kHz, fold to at most stereo, detect the tempo,
    /// keep the original beside. Returns the new sample's id.
    pub fn import(&self, src: &Path) -> Result<String, String> {
        let audio = decode::decode(src)?;
        let audio = decode::resample(audio.at_most_stereo(), RATE)?;
        let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("sample");
        let file = src.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
        self.add(stem, &file, &audio, Some(src))
    }

    /// Add audio already in memory (a line-in grab, a render). `src` is copied beside if given.
    pub fn add(&self, name: &str, source: &str, audio: &Audio, src: Option<&Path>) -> Result<String, String> {
        if audio.rate != RATE {
            return Err(format!("audio at {} Hz, the library holds {RATE} Hz", audio.rate));
        }
        std::fs::create_dir_all(&self.root).map_err(|e| format!("cannot make the library ({e})"))?;
        let base = slug(name);
        let mut id = base.clone();
        let mut n = 2;
        while id == "trash" || self.root.join(&id).exists() {
            id = format!("{base}-{n}");
            n += 1;
        }
        let dir = self.dir(&id)?;
        // Built in a hidden folder and renamed at the end, so a power cut leaves no half sample.
        let part = self.root.join(format!(".{id}.part"));
        let _ = std::fs::remove_dir_all(&part);
        let res = (|| -> Result<(), String> {
            std::fs::create_dir_all(&part).map_err(|e| e.to_string())?;
            if let Some(src) = src {
                let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("bin").to_ascii_lowercase();
                std::fs::copy(src, part.join(format!("source.{ext}"))).map_err(|e| format!("cannot copy the file ({e})"))?;
            }
            wav::write(&part.join(AUDIO), audio, 24)?;
            let mut meta = Sample::new(name, source, audio.frames() as u64, audio.channels() as u16);
            meta.tempo = tempo::detect(&audio.mono(), RATE);
            write_json(&part.join(META), &meta)?;
            std::fs::rename(&part, &dir).map_err(|e| e.to_string())?;
            Ok(())
        })();
        if res.is_err() {
            let _ = std::fs::remove_dir_all(&part);
        }
        res?;
        Ok(id)
    }

    pub fn meta(&self, id: &str) -> Result<Sample, String> {
        let p = self.dir(id)?.join(META);
        let s = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        serde_json::from_str(&s).map_err(|e| format!("{}: {e}", p.display()))
    }

    pub fn save(&self, id: &str, s: &Sample) -> Result<(), String> {
        write_json(&self.dir(id)?.join(META), s)
    }

    pub fn audio(&self, id: &str) -> Result<Audio, String> {
        wav::read(&self.dir(id)?.join(AUDIO))
    }

    /// Every sample, by name.
    pub fn list(&self) -> Vec<(String, Sample)> {
        let Ok(rd) = std::fs::read_dir(&self.root) else { return Vec::new() };
        let mut v: Vec<(String, Sample)> = rd
            .flatten()
            .filter_map(|e| {
                let id = e.file_name().to_str()?.to_string();
                if id.starts_with('.') || id == "trash" {
                    return None;
                }
                Some((id.clone(), self.meta(&id).ok()?))
            })
            .collect();
        v.sort_by(|a, b| a.1.name.to_lowercase().cmp(&b.1.name.to_lowercase()));
        v
    }

    /// Move a sample to `trash/` (a later id with the same name gets a fresh folder).
    pub fn remove(&self, id: &str) -> Result<(), String> {
        let src = self.dir(id)?;
        let trash = self.root.join("trash");
        std::fs::create_dir_all(&trash).map_err(|e| e.to_string())?;
        let mut dest = trash.join(id);
        let mut n = 2;
        while dest.exists() {
            dest = trash.join(format!("{id}-{n}"));
            n += 1;
        }
        std::fs::rename(src, dest).map_err(|e| e.to_string())
    }
}

fn write_json(path: &Path, s: &Sample) -> Result<(), String> {
    let tmp = path.with_extension("json.part");
    let body = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    let res = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(body.as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)?;
        if let Some(dir) = path.parent() {
            if let Ok(d) = std::fs::File::open(dir) {
                let _ = d.sync_all();
            }
        }
        Ok(())
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chop::tests::hits;

    fn fresh(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("samples-lib-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn import_resamples_keeps_the_original_and_names_uniquely() {
        let d = fresh("import");
        let src = d.join("Amen Break.wav");
        // 48 kHz stereo, 120 BPM hits for 4 s.
        let at: Vec<(f32, f32)> = (0..8).map(|k| (k as f32 * 0.5, 0.8)).collect();
        let m = hits(48000, 4.0, &at);
        wav::write(&src, &Audio::new(48000, vec![m.clone(), m]), 16).unwrap();
        let lib = Library::new(d.join("samples"));
        let id = lib.import(&src).unwrap();
        assert_eq!(id, "amen-break");
        let s = lib.meta(&id).unwrap();
        assert_eq!(s.name, "Amen Break");
        assert_eq!(s.source, "Amen Break.wav");
        assert_eq!(s.frames, 4 * 44100);
        assert_eq!(s.channels, 2);
        assert!(s.tempo.is_some_and(|t| (t - 120.0).abs() < 1.0), "{:?}", s.tempo);
        assert!(lib.dir(&id).unwrap().join("source.wav").exists());
        assert_eq!(lib.audio(&id).unwrap().rate, 44100);
        assert_eq!(lib.import(&src).unwrap(), "amen-break-2");
        assert_eq!(lib.list().len(), 2);
        lib.remove("amen-break").unwrap();
        assert_eq!(lib.list().iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), vec!["amen-break-2"]);
    }

    #[test]
    fn a_bad_file_leaves_nothing_behind() {
        let d = fresh("bad");
        let src = d.join("x.mp3");
        std::fs::write(&src, b"nope").unwrap();
        let lib = Library::new(d.join("samples"));
        assert!(lib.import(&src).is_err());
        assert!(lib.list().is_empty());
    }

    #[test]
    fn edits_save_and_reload() {
        let d = fresh("save");
        let lib = Library::new(d.join("samples"));
        let id = lib.add("Hey", "", &Audio::new(RATE, vec![vec![0.1; 4410]]), None).unwrap();
        let mut s = lib.meta(&id).unwrap();
        s.slices = crate::chop::even(0, 4410, 2);
        lib.save(&id, &s).unwrap();
        assert_eq!(lib.meta(&id).unwrap().slices.len(), 2);
    }

    #[test]
    fn path_traversal_ids_are_rejected_and_sibling_dirs_stay_untouched() {
        let d = fresh("traversal");
        let sounds = d.join("sounds");
        std::fs::create_dir_all(&sounds).unwrap();
        std::fs::write(sounds.join("song.json"), "{}").unwrap();
        let lib = Library::new(d.join("samples"));
        std::fs::create_dir_all(&lib.root).unwrap();

        let sample = Sample::new("x", "", 0, 1);
        for bad in ["../sounds", "..", ".", "", "/etc", "a/b", "a\\b", "trash", ".hidden"] {
            assert!(lib.dir(bad).is_err(), "dir accepted {bad:?}");
            assert!(lib.remove(bad).is_err(), "remove accepted {bad:?}");
            assert!(lib.meta(bad).is_err(), "meta accepted {bad:?}");
            assert!(lib.save(bad, &sample).is_err(), "save accepted {bad:?}");
            assert!(lib.audio(bad).is_err(), "audio accepted {bad:?}");
        }
        assert!(sounds.join("song.json").exists(), "sibling sounds dir must be untouched");
    }
}
