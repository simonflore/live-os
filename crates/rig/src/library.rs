// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The preset library: sounds (one layer: its plugin and whole state, keys, level, sends, own FX)
//! and steps (all of a step's sounds, as a stage keyboard's program holds its layers), each one JSON file under
//! `/storage/mpc-live-os/library/sounds/` or `.../steps/`, beside the songs' sounds. Ours (
//! 2026-12-08): presets are kept apart from the songs, so they can be built (also by Claude) without
//! touching a song, and put on any step.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::sounds::Layer;

pub const FORMAT: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Sound,
    Step,
}

impl Kind {
    pub fn parse(s: &str) -> Option<Kind> {
        match s.to_lowercase().as_str() {
            "sound" | "sounds" | "layer" => Some(Kind::Sound),
            "step" | "steps" | "program" => Some(Kind::Step),
            _ => None,
        }
    }

    fn folder(self) -> &'static str {
        match self {
            Kind::Sound => "sounds",
            Kind::Step => "steps",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub format: u32,
    pub kind: Kind,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Where it was saved from ("Song title · Verse"), for people reading the list.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub from: String,
    /// One for a sound preset; a step's sounds in order for a step preset.
    pub layers: Vec<Layer>,
    /// A step preset has a scene II (each layer's `mute_ii`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub scene_ii: bool,
    /// A step preset's own FX (reverb, delay, racks), which its sounds' sends reach.
    #[serde(default, skip_serializing_if = "crate::sounds::StepFx::is_clean")]
    pub fx: crate::sounds::StepFx,
}

/// The tag a preset gets once the player has written over it from the screen (`update`): an
/// importer leaves such a preset alone when it runs again.
pub const EDITED: &str = "edited";

/// Where a library preset came from, for filtering the browser and auditioning (`TryPresets`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Source {
    #[default]
    All,
    Factory,
    Mine,
    Imported,
}

impl Source {
    pub const ALL: [Source; 4] = [Source::All, Source::Factory, Source::Mine, Source::Imported];

    pub fn of_preset(tags: &[String], from: &str) -> Source {
        if tags.iter().any(|t| t.eq_ignore_ascii_case("factory")) {
            Source::Factory
        } else if tags.iter().any(|t| t.eq_ignore_ascii_case("import") || t.starts_with("Backup "))
            || from.contains(" · Backup ")
            || from.contains(" · Bank ")
        {
            Source::Imported
        } else {
            Source::Mine
        }
    }

    pub fn matches(self, tags: &[String], from: &str) -> bool {
        self == Source::All || self == Source::of_preset(tags, from)
    }

    pub fn parse(s: &str) -> Source {
        match s.trim().to_lowercase().as_str() {
            "factory" => Source::Factory,
            "mine" => Source::Mine,
            "imported" | "import" => Source::Imported,
            _ => Source::All,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Source::All => "",
            Source::Factory => "factory",
            Source::Mine => "mine",
            Source::Imported => "imported",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Source::All => "All",
            Source::Factory => "Factory",
            Source::Mine => "Mine",
            Source::Imported => "Imported",
        }
    }
}

impl Preset {
    /// Written over from the screen since it was first saved or imported (`update`).
    pub fn is_edited(&self) -> bool {
        self.tags.iter().any(|t| t == EDITED)
    }
}

/// The library folder beside the songs' sounds folder.
pub fn dir_for(sounds_dir: &Path) -> PathBuf {
    sounds_dir.with_file_name("library")
}

/// A file name for `name`: letters and digits kept (lower case), the rest one dash.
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
    if s.is_empty() {
        "preset".into()
    } else {
        s
    }
}

pub fn path(dir: &Path, kind: Kind, name: &str) -> PathBuf {
    dir.join(kind.folder()).join(format!("{}.json", slug(name)))
}

/// Writes a preset; an existing one of the same name only with `replace` (it goes to the trash).
pub fn save(dir: &Path, p: &Preset, replace: bool) -> Result<PathBuf, String> {
    if p.name.trim().is_empty() {
        return Err("A preset needs a name".into());
    }
    let f = path(dir, p.kind, &p.name);
    if f.exists() && !replace {
        return Err(format!("A {} preset called '{}' exists already (replace it, or pick another name)", p.kind.folder().trim_end_matches('s'), p.name));
    }
    let text = serde_json::to_string_pretty(p).map_err(|e| e.to_string())?;
    if f.exists() {
        // The one replaced stays in the trash: copied there first, so the preset is never
        // missing; the new one then takes its place in one rename.
        let trash = dir.join("trash").join(p.kind.folder()).join(f.file_name().unwrap());
        copy_atomic(&f, &trash)?;
    }
    setlist::write_atomic(&f, text.as_bytes()).map_err(|e| e.to_string())?;
    Ok(f)
}

/// Writes `p` over the preset of the same name, which must exist: its name as written, notes,
/// tags and where it came from are kept, only the sounds (and FX) change; the one replaced goes
/// to the trash. Ours (2026-12-09): any preset can be updated, imported ones too, as they
/// are the player's sounds. The first time one is, it is kept as it was in `originals/`
/// (`original`), never overwritten, and tagged `edited`, so an importer run again with replace
/// leaves it alone.
pub fn update(dir: &Path, mut p: Preset) -> Result<(PathBuf, Preset), String> {
    let old = load(dir, p.kind, &p.name)?;
    let keep = dir.join("originals").join(p.kind.folder()).join(format!("{}.json", slug(&old.name)));
    if !old.is_edited() && !keep.exists() {
        copy_atomic(&path(dir, p.kind, &old.name), &keep)?;
    }
    p.name = old.name.clone();
    p.notes = old.notes.clone();
    p.from = old.from.clone();
    p.tags = old.tags.clone();
    if !old.is_edited() {
        p.tags.push(EDITED.into());
    }
    let f = save(dir, &p, true)?;
    Ok((f, p))
}

/// Copies `from` to `to` whole or not at all (a temporary file, then a rename), so a power cut
/// never leaves half a file there.
fn copy_atomic(from: &Path, to: &Path) -> Result<(), String> {
    let bytes = std::fs::read(from).map_err(|e| e.to_string())?;
    setlist::write_atomic(to, &bytes).map_err(|e| e.to_string())
}

/// A preset as it was before the player first updated it (`update`).
pub fn original(dir: &Path, kind: Kind, name: &str) -> Option<Preset> {
    let f = dir.join("originals").join(kind.folder()).join(format!("{}.json", slug(name)));
    serde_json::from_str(&std::fs::read_to_string(f).ok()?).ok()
}

pub fn load(dir: &Path, kind: Kind, name: &str) -> Result<Preset, String> {
    let f = path(dir, kind, name);
    let text = std::fs::read_to_string(&f).map_err(|_| format!("No {} preset called '{name}'", kind.folder().trim_end_matches('s')))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", f.display()))
}

/// Every preset of `kind`, by name.
pub fn list(dir: &Path, kind: Kind) -> Vec<Preset> {
    let Ok(rd) = std::fs::read_dir(dir.join(kind.folder())) else { return Vec::new() };
    let mut v: Vec<Preset> = rd
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| serde_json::from_str(&std::fs::read_to_string(e.path()).ok()?).ok())
        .collect();
    v.sort_by_key(|p: &Preset| p.name.to_lowercase());
    v
}

/// Moves a preset into the library's `trash` folder (kept, never deleted here).
pub fn remove(dir: &Path, kind: Kind, name: &str) -> Result<(), String> {
    let f = path(dir, kind, name);
    if !f.exists() {
        return Err(format!("No {} preset called '{name}'", kind.folder().trim_end_matches('s')));
    }
    let trash = dir.join("trash").join(kind.folder());
    std::fs::create_dir_all(&trash).map_err(|e| e.to_string())?;
    std::fs::rename(&f, trash.join(f.file_name().unwrap())).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_round_trip_and_are_not_overwritten_by_accident() {
        let d = std::env::temp_dir().join(format!("rig-library-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = Preset { format: FORMAT, kind: Kind::Sound, name: "Warm Pad / 2".into(), notes: String::new(), tags: vec!["pad".into()], from: String::new(), layers: vec![Layer::new("Maker - VST - Pad")], scene_ii: false, fx: Default::default() };
        let f = save(&d, &p, false).unwrap();
        assert!(f.ends_with("sounds/warm-pad-2.json"));
        assert!(save(&d, &p, false).is_err());
        save(&d, &p, true).unwrap();
        assert!(d.join("trash/sounds/warm-pad-2.json").exists(), "the one replaced is kept");
        assert_eq!(load(&d, Kind::Sound, "warm pad 2").unwrap(), p);
        assert_eq!(list(&d, Kind::Sound).len(), 1);
        assert!(list(&d, Kind::Step).is_empty());
        remove(&d, Kind::Sound, "Warm Pad / 2").unwrap();
        assert!(list(&d, Kind::Sound).is_empty());
        assert!(d.join("trash/sounds/warm-pad-2.json").exists());
        assert_eq!(dir_for(Path::new("/storage/mpc-live-os/sounds")), Path::new("/storage/mpc-live-os/library"));
        assert_eq!(slug("  "), "preset");
    }

    #[test]
    fn updating_a_preset_keeps_its_name_and_tags_and_its_first_version() {
        let d = std::env::temp_dir().join(format!("rig-library-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut p = Preset { format: FORMAT, kind: Kind::Sound, name: "Grand Bright".into(), notes: "from the keyboard".into(), tags: vec!["import".into(), "B1".into()], from: "Keyboard · B1 · Bank A".into(), layers: vec![Layer::new("Stage Piano")], scene_ii: false, fx: Default::default() };
        assert!(update(&d, p.clone()).is_err(), "only a preset that exists is updated");
        save(&d, &p, false).unwrap();
        p.layers[0].level_db = -3.0;
        let mine = Preset { name: "grand bright".into(), notes: String::new(), tags: Vec::new(), from: "Song · Verse".into(), ..p.clone() };
        let (_, done) = update(&d, mine).unwrap();
        assert_eq!((done.name.as_str(), done.from.as_str(), done.notes.as_str()), ("Grand Bright", "Keyboard · B1 · Bank A", "from the keyboard"));
        assert_eq!(done.tags, ["import", "B1", EDITED]);
        let now = load(&d, Kind::Sound, "Grand Bright").unwrap();
        assert_eq!(now.layers[0].level_db, -3.0);
        assert!(now.is_edited());
        let orig = original(&d, Kind::Sound, "Grand Bright").unwrap();
        assert_eq!(orig.layers[0].level_db, 0.0, "as it was imported");
        // Again: the original stays the import, the tag is not doubled.
        let mut again = now.clone();
        again.layers[0].level_db = -6.0;
        let (_, done) = update(&d, again).unwrap();
        assert_eq!(done.tags, ["import", "B1", EDITED]);
        assert_eq!(original(&d, Kind::Sound, "Grand Bright").unwrap().layers[0].level_db, 0.0);
        // One saved from the screen the same way.
        let own = Preset { name: "Mine".into(), tags: vec!["pad".into()], ..p.clone() };
        save(&d, &own, false).unwrap();
        let (_, done) = update(&d, own).unwrap();
        assert_eq!(done.tags, ["pad", EDITED]);
        assert!(original(&d, Kind::Sound, "Mine").is_some());
    }

    #[test]
    fn a_replace_that_cannot_write_leaves_the_old_preset_in_place() {
        let d = std::env::temp_dir().join(format!("rig-library-replace-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = Preset { format: FORMAT, kind: Kind::Sound, name: "Pad".into(), notes: String::new(), tags: Vec::new(), from: String::new(), layers: vec![Layer::new("Pad")], scene_ii: false, fx: Default::default() };
        let f = save(&d, &p, false).unwrap();
        // The replace cannot be written: a folder (not empty) sits where the old one goes in the
        // trash. Temporary names carry a counter since write_atomic got one, so the trash is the
        // place a test can still block.
        std::fs::create_dir_all(d.join("trash").join(Kind::Sound.folder()).join(f.file_name().unwrap()).join("in the way")).unwrap();
        let mut newer = p.clone();
        newer.layers[0].level_db = -6.0;
        assert!(save(&d, &newer, true).is_err());
        assert_eq!(load(&d, Kind::Sound, "Pad").unwrap(), p, "the old one is still the preset");
    }
}
