// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The Setups sheet (ui/setups.slint, docs/setups.md): the whole setup saved to the SD card (or a
//! stick) and the saved ones listed to restore. The screen does the saving itself, off its thread,
//! as it does Wi-Fi: lived keeps playing meanwhile. A restore is only asked for here (`setup::request`);
//! lived carries it out when it starts again, so a save while playing can't land in the middle.

use std::path::{Path, PathBuf};

use common::drives::{Drive, Kind};

/// A setup in the list, and where it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub name: String,
    pub detail: String,
    /// The icon: "sd", "usb", or "keep" for a restore's backup on the MPC.
    pub place: String,
    pub warn: String,
    pub folder: PathBuf,
}

/// The setups on the cards and sticks (newest first, SD before USB), then the backups restores
/// made on the MPC. `plugins` is the plugin folder, to name what a setup needs and lacks.
pub fn rows(root: &Path, plugins: &Path, drives: &[Drive]) -> Vec<Row> {
    let mut found: Vec<(&str, setup::Found)> = Vec::new();
    let mut ds: Vec<&Drive> = drives.iter().collect();
    ds.sort_by_key(|d| d.kind != Kind::Sd);
    for d in ds {
        let place = if d.kind == Kind::Sd { "sd" } else { "usb" };
        found.extend(setup::list(&d.path.join(setup::ON_DRIVE)).into_iter().map(|f| (place, f)));
    }
    found.extend(setup::backups(root).into_iter().map(|f| ("keep", f)));
    found
        .into_iter()
        .map(|(place, f)| {
            let m = &f.manifest;
            let missing = setup::missing_plugins(m, plugins);
            let warn = match missing.len() {
                0 => String::new(),
                1 => format!("Needs a plugin that is not installed: {}", missing[0]),
                n => format!("Needs {n} plugins that are not installed: {}", missing.join(", ")),
            };
            let on = if place == "keep" { "kept on the MPC · ".to_string() } else { String::new() };
            Row { name: m.name.clone(), detail: format!("{on}{} · {}", setup::when_text(&m.created), m.summary()), place: place.into(), warn, folder: f.folder.clone() }
        })
        .collect()
}

/// Where Save goes: the SD card, else the first stick. Its line for the screen.
pub fn target(drives: &[Drive]) -> Option<(PathBuf, String)> {
    let d = drives.iter().find(|d| d.kind == Kind::Sd).or(drives.first())?;
    let what = if d.kind == Kind::Sd { "SD card" } else { "USB stick" };
    let free = setup::free_bytes(&d.path).map(|b| format!(" · {} free", setup::size_text(b))).unwrap_or_default();
    Some((d.path.join(setup::ON_DRIVE), format!("{what} {}{free}", d.label)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(n: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ui-setups-{n}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn lists_the_cards_setups_then_the_backups_and_names_missing_plugins() {
        let (root, card, stick, plugins) = (tmp("root"), tmp("card"), tmp("stick"), tmp("plugins"));
        std::fs::create_dir_all(root.join("sounds")).unwrap();
        std::fs::write(root.join("sounds/s.json"), r#"{"layers": [{"plugin": "JN-106"}]}"#).unwrap();
        let o = setup::ExportOptions { with_samples: true, made_by: String::new() };
        let mut none = |_: u64, _: u64, _: &str| {};
        setup::export(&root, &stick.join(setup::ON_DRIVE), "On the stick", &o, &mut none).unwrap();
        let on_card = setup::export(&root, &card.join(setup::ON_DRIVE), "Band B", &o, &mut none).unwrap();
        setup::request(&root, &on_card).unwrap();
        setup::resume(&root, &mut none).unwrap().unwrap();
        let drives = vec![
            Drive { kind: Kind::Usb, device: "/dev/sda1".into(), path: stick.clone(), label: "KINGSTON".into() },
            Drive { kind: Kind::Sd, device: "/dev/mmcblk1p1".into(), path: card.clone(), label: "3333".into() },
        ];
        let r = rows(&root, &plugins, &drives);
        let names: Vec<(&str, &str)> = r.iter().map(|r| (r.name.as_str(), r.place.as_str())).collect();
        assert_eq!(names, [("Band B", "sd"), ("On the stick", "usb"), ("Before Band B", "keep")]);
        assert_eq!(r[0].warn, "Needs a plugin that is not installed: JN-106");
        assert!(r[2].detail.starts_with("kept on the MPC · "));
        let (dir, line) = target(&drives).unwrap();
        assert_eq!(dir, card.join(setup::ON_DRIVE));
        assert!(line.starts_with("SD card 3333 · "), "{line}");
        assert_eq!(target(&[]), None);
    }
}
