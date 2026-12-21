// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The player's setup as one folder that can go on an SD card, and back (docs/setups.md).
//!
//! Ours (2026-12-10): a setup is everything the player made on the unit: the global settings,
//! the devices, every song's sounds, the preset library, the cached set and its pick, the
//! samples and MIDI files. It is a plain folder (`setup.json` plus `files/`, the same paths as
//! under `/storage/mpc-live-os`) so a Mac can read it, an exFAT card holds it, and no archive
//! tool is needed. Live OS itself, its settings for this unit (`live/`), plugins and extensions
//! (which can hold keys) stay out: the manifest only names the plugins the sounds use and the
//! extensions that were installed, so a restore can say what is missing.
//!
//! A restore never mixes two setups: what the setup covers is moved aside whole into
//! `backup/setup-<time>/` (itself a setup, so it can be restored to undo), then the new files
//! go in. It runs while lived is not playing (at its start), staged first so a pulled card
//! changes nothing, and in steps that pick up again after a power cut.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Version of `setup.json`. Adding an optional field does not need a bump; a reader refuses a
/// newer one.
pub const FORMAT: u32 = 1;
/// The manifest in a setup folder. Written last: a folder without it is not a setup.
pub const MANIFEST: &str = "setup.json";
/// The setup's files, under the same paths as under the Live OS folder.
pub const FILES: &str = "files";
/// The folder on a card or stick that holds setups.
pub const ON_DRIVE: &str = "Live OS Setups";
/// Under the Live OS folder: the setups a restore moved aside.
pub const BACKUPS: &str = "backup";
/// A restore's backup folder starts with this.
pub const BACKUP_PREFIX: &str = "setup-";
/// Restore backups kept; older ones are removed after a restore.
pub const KEEP_BACKUPS: usize = 3;
/// The restore asked for and how far it got, under the Live OS folder.
pub const PENDING: &str = "setup-restore.json";
/// Where a restore copies the setup to before anything is swapped.
pub const STAGING: &str = ".setup-staging";

/// What a setup holds, as paths under the Live OS folder. A folder goes whole, less what
/// `skipped` leaves out. A file item also covers its `.bak`, the last good copy.
pub const ITEMS: &[&str] = &[
    "global.json",
    "levels.json",
    "devices.json",
    "plugin-env",
    "setlist.json",
    "setlist.txt",
    "setlist-choice",
    "sounds",
    "library/sounds",
    "library/steps",
    "midi",
    SAMPLES,
];
/// The sample library: in a setup unless left out (it can be large).
pub const SAMPLES: &str = "samples";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Path under `files/`, with `/`.
    pub path: String,
    pub size: u64,
    /// Checked on restore. A backup made by a restore has none (it was moved, not copied).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    /// The player's name for it ("Wintermarkt", "Band B").
    pub name: String,
    /// When it was made, UTC, "YYYY-MM-DDTHH:MM:SSZ".
    pub created: String,
    /// The Live OS that made it.
    #[serde(default)]
    pub made_by: String,
    /// What it covers (`ITEMS`): on restore these are replaced, even when it has no files for
    /// one (a band without MIDI files leaves none of the other band's behind). Others stay.
    pub items: Vec<String>,
    pub files: Vec<Entry>,
    /// Plugin folders its sounds and presets use (`/storage/VST2 Plugins/<name>`).
    #[serde(default)]
    pub plugins: Vec<String>,
    /// Extensions installed when it was made. They are not in it.
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub songs: usize,
    #[serde(default)]
    pub presets: usize,
    #[serde(default)]
    pub samples: usize,
}

impl Manifest {
    pub fn bytes(&self) -> u64 {
        self.files.iter().fold(0u64, |acc, f| acc.saturating_add(f.size))
    }

    pub fn has_samples(&self) -> bool {
        self.items.iter().any(|i| i == SAMPLES)
    }

    /// One line for a list: "12 songs · 40 presets · 3 samples · 210 MB".
    pub fn summary(&self) -> String {
        let mut s = format!("{} songs · {} presets", self.songs, self.presets);
        if self.has_samples() {
            s += &format!(" · {} samples", self.samples);
        } else {
            s += " · no samples";
        }
        s + " · " + &size_text(self.bytes())
    }
}

/// "840 KB", "12 MB", "1.4 GB".
pub fn size_text(b: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let b = b as f64;
    if b < MB {
        format!("{} KB", ((b / 1024.0).ceil() as u64).max(if b > 0.0 { 1 } else { 0 }))
    } else if b < 1024.0 * MB {
        format!("{:.0} MB", b / MB)
    } else {
        format!("{:.1} GB", b / MB / 1024.0)
    }
}

/// A folder name that FAT and exFAT accept, from the player's name for the setup.
pub fn folder_name(name: &str) -> String {
    let s: String = name.trim().chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '-' } else { c }).collect();
    let s = s.trim_matches(|c: char| c == '.' || c == ' ');
    let s: String = s.chars().take(64).collect();
    let s = s.trim_end_matches(|c: char| c == '.' || c == ' ').to_string();
    if s.is_empty() { "Setup".into() } else { s }
}

/// Left out of a setup: temp files of an interrupted write, hidden files, the trash folders
/// (removed samples and presets) and the `.bak` copies inside folders.
pub fn skipped(rel: &str) -> bool {
    rel.split('/').any(|c| c.starts_with('.') || c == "trash" || c.contains(".tmp")) || (rel.contains('/') && rel.ends_with(".bak"))
}

/// What goes in: (path under the Live OS folder, size), in path order.
pub fn plan(root: &Path, with_samples: bool) -> io::Result<(Vec<String>, Vec<(String, u64)>)> {
    let items: Vec<String> = ITEMS.iter().filter(|i| with_samples || **i != SAMPLES).map(|s| s.to_string()).collect();
    let mut files = Vec::new();
    for it in &items {
        walk(root, it, &mut files)?;
    }
    files.sort();
    Ok((items, files))
}

fn walk(root: &Path, rel: &str, out: &mut Vec<(String, u64)>) -> io::Result<()> {
    if skipped(rel) {
        return Ok(());
    }
    let p = root.join(rel);
    let md = match fs::symlink_metadata(&p) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if md.is_file() {
        out.push((rel.to_string(), md.len()));
    } else if md.is_dir() {
        let mut names: Vec<String> = fs::read_dir(&p)?.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        for n in names {
            walk(root, &format!("{rel}/{n}"), out)?;
        }
    }
    Ok(())
}

/// Progress: bytes done, bytes in all, the file at hand.
pub type Progress<'a> = dyn FnMut(u64, u64, &str) + 'a;

pub struct ExportOptions {
    pub with_samples: bool,
    /// "Live OS 0.1.0 abc1234".
    pub made_by: String,
}

/// Writes the setup at `root` as `parent/<name>/` and gives its folder. An older setup of that
/// name is replaced only once the new one is complete.
pub fn export(root: &Path, parent: &Path, name: &str, opts: &ExportOptions, progress: &mut Progress) -> Result<PathBuf, String> {
    let (items, files) = plan(root, opts.with_samples).map_err(|e| format!("reading {}: {e}", root.display()))?;
    let total: u64 = files.iter().fold(0u64, |acc, f| acc.saturating_add(f.1));
    let needed = files.iter().try_fold(1u64 << 20, |acc, f| acc.checked_add(f.1));
    fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    if let Some(free) = free_bytes(parent) {
        if needed.map_or(true, |n| free < n) {
            return Err(format!("Not enough room on the card: {} needed, {} free", size_text(total), size_text(free)));
        }
    }
    let folder = folder_name(name);
    let dest = parent.join(&folder);
    let part = parent.join(format!("{folder}.partial"));
    let _ = fs::remove_dir_all(&part);
    let result = (|| -> Result<(), String> {
        let mut entries = Vec::new();
        let mut done = 0u64;
        for (rel, _) in &files {
            progress(done, total, rel);
            let (size, sha) = copy_hashing(&root.join(rel), &part.join(FILES).join(rel), None).map_err(|e| format!("{rel}: {e}"))?;
            done = done.saturating_add(size);
            entries.push(Entry { path: rel.clone(), size, sha256: Some(sha) });
        }
        progress(done, total, "");
        let m = Manifest {
            format: FORMAT,
            name: name.trim().to_string(),
            created: setlist::now_utc(),
            made_by: opts.made_by.clone(),
            items,
            plugins: plugins_used(root, &files),
            extensions: names_in(&root.join("extensions")),
            songs: files.iter().filter(|(r, _)| r.starts_with("sounds/") && r.ends_with(".json")).count(),
            presets: files.iter().filter(|(r, _)| r.starts_with("library/") && r.ends_with(".json")).count(),
            samples: files.iter().filter(|(r, _)| r.starts_with("samples/") && r.ends_with("/sample.json")).count(),
            files: entries,
        };
        fs::write(part.join("README.txt"), README).map_err(|e| e.to_string())?;
        let json = serde_json::to_vec_pretty(&m).map_err(|e| e.to_string())?;
        write_synced(&part.join(MANIFEST), &json).map_err(|e| format!("{MANIFEST}: {e}"))?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = fs::remove_dir_all(&part);
        return Err(e);
    }
    let old = parent.join(format!("{folder}.old"));
    let _ = fs::remove_dir_all(&old);
    let moved_old = if dest.exists() {
        fs::rename(&dest, &old).map_err(|e| format!("{}: {e}", dest.display()))?;
        true
    } else {
        false
    };
    if let Err(e) = fs::rename(&part, &dest) {
        if moved_old {
            let _ = fs::rename(&old, &dest);
        }
        let _ = fs::remove_dir_all(&part);
        return Err(format!("{}: {e}", dest.display()));
    }
    let _ = fs::remove_dir_all(&old);
    sync_dir(parent);
    Ok(dest)
}

const README: &str = "A Live OS setup: the settings, sounds, presets, set and samples of one MPC.\n\
Restore it on the MPC: Settings > Setups. setup.json lists every file with its checksum;\n\
files/ holds them under the same paths as /storage/mpc-live-os. Plugins and extensions are\n\
not in it: setup.json names the plugins its sounds need.\n";

/// The setup in `folder`, if it is one this Live OS can read.
pub fn read(folder: &Path) -> Result<Manifest, String> {
    let p = folder.join(MANIFEST);
    let b = fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    let m: Manifest = serde_json::from_slice(&b).map_err(|e| format!("{}: {e}", p.display()))?;
    if m.format == 0 {
        return Err(format!("{}: unsupported setup format 0", p.display()));
    }
    if m.format > FORMAT {
        return Err(format!("{} was made by a newer Live OS (format {}): update first", m.name, m.format));
    }
    for f in &m.files {
        if !safe_rel(&f.path) || !m.items.iter().any(|i| under(&f.path, i)) {
            return Err(format!("{}: {} is not a setup file", p.display(), f.path));
        }
    }
    if m.items.iter().any(|i| !ITEMS.contains(&i.as_str())) {
        return Err(format!("{}: it covers something this Live OS does not know", p.display()));
    }
    Ok(m)
}

/// A setup found in a folder.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub folder: PathBuf,
    pub manifest: Manifest,
}

/// The setups in `dir` (its folders that hold a readable `setup.json`), newest first.
pub fn list(dir: &Path) -> Vec<Found> {
    let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<Found> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir() && !p.extension().is_some_and(|x| x == "partial" || x == "old"))
        .filter_map(|folder| read(&folder).ok().map(|manifest| Found { folder, manifest }))
        .collect();
    v.sort_by(|a, b| b.manifest.created.cmp(&a.manifest.created).then(a.folder.cmp(&b.folder)));
    v
}

/// The restore backups under the Live OS folder, newest first.
pub fn backups(root: &Path) -> Vec<Found> {
    list(&root.join(BACKUPS)).into_iter().filter(|f| f.folder.file_name().is_some_and(|n| n.to_string_lossy().starts_with(BACKUP_PREFIX))).collect()
}

/// Plugins the setup's sounds use that are not in `plugins_dir`.
pub fn missing_plugins(m: &Manifest, plugins_dir: &Path) -> Vec<String> {
    m.plugins.iter().filter(|p| !plugins_dir.join(p).is_dir()).cloned().collect()
}

/// Every `"plugin": "<folder>"` in the setup's JSON files: songs, presets, devices.
fn plugins_used(root: &Path, files: &[(String, u64)]) -> Vec<String> {
    fn visit(v: &serde_json::Value, out: &mut std::collections::BTreeSet<String>) {
        match v {
            serde_json::Value::Object(m) => {
                for (k, x) in m {
                    match (k.as_str(), x) {
                        ("plugin", serde_json::Value::String(s)) if !s.is_empty() => {
                            out.insert(s.clone());
                        }
                        _ => visit(x, out),
                    }
                }
            }
            serde_json::Value::Array(a) => a.iter().for_each(|x| visit(x, out)),
            _ => {}
        }
    }
    let mut out = std::collections::BTreeSet::new();
    for (rel, size) in files {
        let json = rel.ends_with(".json") && !rel.starts_with("samples/") && *size < 64 << 20;
        if let Some(v) = json.then(|| fs::read(root.join(rel)).ok()).flatten().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()) {
            visit(&v, &mut out);
        }
    }
    out.into_iter().collect()
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir).map(|rd| rd.filter_map(|e| e.ok()).filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    v.sort();
    v
}

fn safe_rel(p: &str) -> bool {
    !p.is_empty() && !p.starts_with('/') && !p.contains('\\') && p.split('/').all(|c| !c.is_empty() && c != "." && c != "..")
}

/// `path` is `item` or inside it.
fn under(path: &str, item: &str) -> bool {
    path == item || path.strip_prefix(item).is_some_and(|r| r.starts_with('/'))
}

/// Rejects symlinks anywhere along `base/rel` (including `base` itself).
fn reject_symlinks_in(base: &Path, rel: &str) -> io::Result<()> {
    if fs::symlink_metadata(base)?.file_type().is_symlink() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "symlink is not allowed"));
    }
    let mut cur = base.to_path_buf();
    let parts: Vec<&str> = rel.split('/').collect();
    for (idx, part) in parts.iter().enumerate() {
        cur.push(part);
        let ft = fs::symlink_metadata(&cur)?.file_type();
        if ft.is_symlink() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "symlink is not allowed"));
        }
        if idx + 1 < parts.len() && !ft.is_dir() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a directory"));
        }
    }
    Ok(())
}

/// Copies `from` to `to` (parents made), synced, and gives its size and sha256. With `want`,
/// a different checksum is an error.
fn copy_hashing(from: &Path, to: &Path, want: Option<&str>) -> io::Result<(u64, String)> {
    let md = fs::symlink_metadata(from)?;
    if !md.file_type().is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a regular file"));
    }
    if let Some(d) = to.parent() {
        fs::create_dir_all(d)?;
    }
    #[cfg(unix)]
    let mut r = {
        use std::os::unix::fs::OpenOptionsExt;
        fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(from)?
    };
    #[cfg(not(unix))]
    let mut r = fs::File::open(from)?;
    let mut w = fs::File::create(to)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut n = 0u64;
    loop {
        let k = r.read(&mut buf)?;
        if k == 0 {
            break;
        }
        h.update(&buf[..k]);
        w.write_all(&buf[..k])?;
        n = n.saturating_add(k as u64);
    }
    w.sync_all()?;
    let sha = hex(&h.finalize());
    if want.is_some_and(|x| !x.eq_ignore_ascii_case(&sha)) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "damaged (checksum differs)"));
    }
    Ok((n, sha))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn write_synced(p: &Path, b: &[u8]) -> io::Result<()> {
    let mut f = fs::File::create(p)?;
    f.write_all(b)?;
    f.sync_all()
}

fn sync_dir(d: &Path) {
    if let Ok(f) = fs::File::open(d) {
        let _ = f.sync_all();
    }
}

/// Free bytes on the filesystem that holds `p`.
pub fn free_bytes(p: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0).then(|| (s.f_bavail as u64).saturating_mul(s.f_frsize as u64))
}

// ------------------------------------------------------------------------------------ restore

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Stage {
    /// Copying the setup into `STAGING` and checking it.
    Copy,
    /// Moving the current files into the backup and the staged ones in.
    Swap,
}

/// The restore asked for (`PENDING`), and how far it got.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Pending {
    from: PathBuf,
    name: String,
    /// Under `BACKUPS`.
    backup: String,
    stage: Stage,
}

/// What a finished restore did.
#[derive(Debug, Clone, PartialEq)]
pub struct Restored {
    pub name: String,
    /// The setup it replaced, which can be restored to undo.
    pub backup: PathBuf,
}

/// Asks for `folder` to be restored at lived's next start (`resume`). Checks that it reads,
/// that /storage has room for a staged copy, and that no other restore is waiting.
pub fn request(root: &Path, folder: &Path) -> Result<Manifest, String> {
    let m = read(folder)?;
    if root.join(PENDING).exists() {
        return Err("A restore is already waiting for Live OS to restart".into());
    }
    let needed = m.files.iter().try_fold(64u64 << 20, |acc, f| acc.checked_add(f.size));
    if let Some(free) = free_bytes(root) {
        if needed.map_or(true, |n| free < n) {
            return Err(format!("Not enough room on the MPC to restore: {} needed, {} free", size_text(m.bytes()), size_text(free)));
        }
    }
    let base = format!("{BACKUP_PREFIX}{}", stamp());
    let backup = (1..).map(|n| if n == 1 { base.clone() } else { format!("{base}-{n}") }).find(|b| !root.join(BACKUPS).join(b).exists()).unwrap_or(base);
    let p = Pending { from: folder.to_path_buf(), name: m.name.clone(), backup, stage: Stage::Copy };
    put_pending(root, &p)?;
    Ok(m)
}

/// A restore is waiting.
pub fn pending(root: &Path) -> bool {
    root.join(PENDING).exists()
}

/// Drops a restore that has not started swapping (it changed nothing yet).
pub fn cancel(root: &Path) -> Result<bool, String> {
    match get_pending(root)? {
        Some(p) if p.stage == Stage::Copy => {
            let _ = fs::remove_dir_all(root.join(STAGING));
            fs::remove_file(root.join(PENDING)).map_err(|e| e.to_string())?;
            Ok(true)
        }
        Some(_) => Err("The restore is half done: it must finish".into()),
        None => Ok(false),
    }
}

/// Carries out a waiting restore, from wherever it got to; None when none waits. Run it before
/// anything reads the setup (lived's start). A setup that can't be read or copied whole (the
/// card was pulled, a file is damaged) is dropped and nothing changes: the error says why.
pub fn resume(root: &Path, progress: &mut Progress) -> Result<Option<Restored>, String> {
    let staging = root.join(STAGING);
    let Some(mut p) = get_pending(root)? else {
        if staging.exists() {
            let _ = fs::remove_dir_all(&staging); // a finished restore's leftovers
        }
        return Ok(None);
    };
    if p.stage == Stage::Copy {
        let copied = (|| -> Result<(), String> {
            let m = read(&p.from)?;
            let _ = fs::remove_dir_all(&staging);
            let total = m.bytes();
            let mut done = 0u64;
            let files_dir = p.from.join(FILES);
            for f in &m.files {
                progress(done, total, &f.path);
                reject_symlinks_in(&files_dir, &f.path).map_err(|e| format!("{}: {e}", f.path))?;
                let (n, _) = copy_hashing(&files_dir.join(&f.path), &staging.join(FILES).join(&f.path), f.sha256.as_deref()).map_err(|e| format!("{}: {e}", f.path))?;
                if n != f.size {
                    return Err(format!("{}: damaged (size differs)", f.path));
                }
                done = done.saturating_add(n);
            }
            progress(done, total, "");
            write_synced(&staging.join(MANIFEST), &serde_json::to_vec_pretty(&m).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
        })();
        if let Err(e) = copied {
            let _ = fs::remove_dir_all(&staging);
            let _ = fs::remove_file(root.join(PENDING));
            return Err(format!("Restore of {} stopped, nothing changed: {e}", p.name));
        }
        p.stage = Stage::Swap;
        put_pending(root, &p)?;
    }
    // Swap: each step can run again after a power cut. The staged manifest is the one checked.
    let backup = root.join(BACKUPS).join(&p.backup);
    if backup.join(MANIFEST).exists() {
        // Cut off after the backup was written: only the tidying was left.
        fs::remove_file(root.join(PENDING)).map_err(|e| e.to_string())?;
        let _ = fs::remove_dir_all(&staging);
        return Ok(Some(Restored { name: p.name, backup }));
    }
    let m = read(&staging).map_err(|e| format!("restore of {}: {e}", p.name))?;
    let bfiles = backup.join(FILES);
    for item in &m.items {
        let staged = staging.join(FILES).join(item);
        // The setup has files for this item and none is staged any more: a run before this one
        // (cut off by the power) already put it in. What is live is the new setup's, so it
        // must not go aside as if it were the old one's (the unit may have had none).
        let put_in = !staged.exists() && m.files.iter().any(|f| under(&f.path, item));
        // A file's `.bak` belongs to the setup it was saved in, so it goes aside with it.
        for n in [item.clone(), format!("{item}.bak")] {
            let (live, old) = (root.join(&n), bfiles.join(&n));
            if !put_in && live.symlink_metadata().is_ok() && old.symlink_metadata().is_err() {
                move_to(&live, &old)?;
            }
        }
        if staged.exists() {
            move_to(&staged, &root.join(item))?;
        }
    }
    // The backup is a setup too, so it can be restored to undo this one.
    let mut files = Vec::new();
    for it in &m.items {
        walk(&bfiles, it, &mut files).map_err(|e| e.to_string())?;
    }
    files.sort();
    let back = Manifest {
        format: FORMAT,
        name: format!("Before {}", p.name),
        created: setlist::now_utc(),
        made_by: "restore".into(),
        items: m.items.clone(),
        plugins: plugins_used(&bfiles, &files),
        extensions: names_in(&root.join("extensions")),
        songs: files.iter().filter(|(r, _)| r.starts_with("sounds/") && r.ends_with(".json")).count(),
        presets: files.iter().filter(|(r, _)| r.starts_with("library/") && r.ends_with(".json")).count(),
        samples: files.iter().filter(|(r, _)| r.starts_with("samples/") && r.ends_with("/sample.json")).count(),
        files: files.into_iter().map(|(path, size)| Entry { path, size, sha256: None }).collect(),
    };
    fs::create_dir_all(&backup).map_err(|e| e.to_string())?;
    write_synced(&backup.join(MANIFEST), &serde_json::to_vec_pretty(&back).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    fs::remove_file(root.join(PENDING)).map_err(|e| e.to_string())?;
    sync_dir(root);
    let _ = fs::remove_dir_all(&staging);
    prune_backups(root, KEEP_BACKUPS);
    Ok(Some(Restored { name: p.name, backup }))
}

/// Removes all but the newest `keep` restore backups.
pub fn prune_backups(root: &Path, keep: usize) {
    let dir = root.join(BACKUPS);
    let Ok(rd) = fs::read_dir(&dir) else { return };
    let mut v: Vec<String> = rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with(BACKUP_PREFIX)).collect();
    v.sort();
    let n = v.len().saturating_sub(keep);
    for old in &v[..n] {
        let _ = fs::remove_dir_all(dir.join(old));
    }
}

/// Renames `from` to `to`, parents made. Both are on /storage, so it is instant.
fn move_to(from: &Path, to: &Path) -> Result<(), String> {
    if let Some(d) = to.parent() {
        fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    fs::rename(from, to).map_err(|e| format!("{} → {}: {e}", from.display(), to.display()))
}

fn put_pending(root: &Path, p: &Pending) -> Result<(), String> {
    setlist::write_atomic(&root.join(PENDING), &serde_json::to_vec_pretty(p).map_err(|e| e.to_string())?).map_err(|e| format!("{PENDING}: {e}"))
}

fn get_pending(root: &Path) -> Result<Option<Pending>, String> {
    match fs::read(root.join(PENDING)) {
        Ok(b) => serde_json::from_slice(&b).map(Some).map_err(|e| format!("{PENDING}: {e}")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{PENDING}: {e}")),
    }
}

/// "20261210-143102", UTC, for folder names (no colons on FAT).
pub fn stamp() -> String {
    setlist::now_utc().replace(['-', ':'], "").replace('T', "-").trim_end_matches('Z').to_string()
}

/// A setup's time as the player reads it, in local time: "10 Dec 2026 15:31".
pub fn when_text(created: &str) -> String {
    let parse = || -> Option<i64> {
        let (d, t) = created.trim_end_matches('Z').split_once('T')?;
        let mut d = d.split('-').map(|x| x.parse::<i64>().ok());
        let (y, mo, da) = (d.next()??, d.next()??, d.next()??);
        let mut t = t.split(':').map(|x| x.parse::<i64>().ok());
        let (h, mi) = (t.next()??, t.next()??);
        // days from civil (Howard Hinnant)
        let y2 = if mo <= 2 { y - 1 } else { y };
        let era = y2.div_euclid(400);
        let yoe = y2 - era * 400;
        let doy = (153 * (mo + if mo > 2 { -3 } else { 9 }) + 2) / 5 + da - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        Some((era * 146097 + doe - 719468) * 86400 + h * 3600 + mi * 60)
    };
    let Some(secs) = parse() else { return created.to_string() };
    let t = secs as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return created.to_string();
    }
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{} {} {} {:02}:{:02}", tm.tm_mday, MONTHS[tm.tm_mon.clamp(0, 11) as usize], tm.tm_year + 1900, tm.tm_hour, tm.tm_min)
}
