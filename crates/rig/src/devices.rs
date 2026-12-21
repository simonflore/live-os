// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Devices: instrument plugins that run all the time, one instance per sound that needs one,
//! single-layer, while Live OS does the layering (`sounds::Global::devices`). Which plugins are
//! devices, and the FX rack plugin, come from `devices.json` beside the songs' sounds folder
//! (`/storage/mpc-live-os/devices.json`), not from the code. Ours (2026-12-09): without the file
//! there are no devices; every plugin is then an ordinary instrument. Ours (2026-12-15): a table
//! that names no rack gets Live FX (`DEFAULT_RACK`, `plugins/live-fx`), the rack Live OS ships,
//! when it is installed; without any rack plugin the built-in reverb and delay are the FX.
//!
//! ```json
//! {
//!   "devices": [
//!     {"name": "Keys Piano", "kind": "piano", "folder": "Maker - VST - Keys Piano",
//!      "shared": {"folder": "Maker - VST - Keys", "env": {"KEYS_DEVICE": "piano"}}}
//!   ],
//!   "rack": {"name": "Keys FX", "kind": "fx", "folder": "Maker - VST - Keys FX",
//!            "shared": {"folder": "Maker - VST - Keys", "env": {"KEYS_DEVICE": "fx"}}},
//!   "hidden": ["Maker - VST - Keys"]
//! }
//! ```
//!
//! A device runs from its own `folder` when that is installed, else from the `shared` folder with
//! the `shared` variables set (one multi-layer plugin playing one kind). `hidden` folders are
//! never offered as instruments.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The file's name, beside the songs' sounds folder.
pub const DEVICES_FILE: &str = "devices.json";

/// The rack Live OS ships (`plugins/live-fx`), in the folder its installer puts it in.
pub const DEFAULT_RACK: (&str, &str) = ("Live FX", "Live OS - VST - Live FX");

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DeviceTable {
    #[serde(default)]
    pub devices: Vec<DeviceDef>,
    /// The FX rack plugin: units in series, as `fxunits` knows them. None: no racks.
    #[serde(default)]
    pub rack: Option<DeviceDef>,
    #[serde(default)]
    pub hidden: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceDef {
    /// The name the player sees and songs save ("Stage Piano").
    pub name: String,
    /// "piano", "organ", "synth" ... (and "fx" for the rack): what a native panel shows.
    pub kind: String,
    /// Its own plugin folder under the plugins folder.
    pub folder: String,
    #[serde(default)]
    pub shared: Option<Shared>,
    /// Its own panel's file (`rig::panel`), from the folder this table is in or absolute. None:
    /// `liveos-panel.json` in the plugin folder it runs from, if there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panel: Option<String>,
}

/// A multi-layer plugin that plays one kind when these variables are set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Shared {
    pub folder: String,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

impl DeviceTable {
    /// The table in `root/devices.json`; none (empty) when the file is missing. A file that does
    /// not read is an error, so a typo shows instead of silently dropping every device.
    pub fn load(root: &Path) -> Result<DeviceTable, String> {
        let p = root.join(DEVICES_FILE);
        match std::fs::read_to_string(&p) {
            Ok(t) => serde_json::from_str::<DeviceTable>(&t).map(DeviceTable::with_default_rack).map_err(|e| format!("{}: {e}", p.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(DeviceTable::default().with_default_rack()),
            Err(e) => Err(format!("{}: {e}", p.display())),
        }
    }

    /// This table, with Live FX as its rack when it names none.
    pub fn with_default_rack(mut self) -> DeviceTable {
        if self.rack.is_none() {
            self.rack = Some(DeviceDef { name: DEFAULT_RACK.0.into(), kind: "fx".into(), folder: DEFAULT_RACK.1.into(), shared: None, panel: None });
        }
        self
    }

    /// The device called `name`.
    pub fn device(&self, name: &str) -> Option<&DeviceDef> {
        self.devices.iter().find(|d| d.name == name)
    }

    /// The device kind a plugin name stands for ("piano"), if it is a device.
    pub fn kind(&self, name: &str) -> Option<&str> {
        self.device(name).map(|d| d.kind.as_str())
    }

    /// The rack plugin's name, if there is one.
    pub fn rack_name(&self) -> Option<&str> {
        self.rack.as_ref().map(|r| r.name.as_str())
    }

    /// The devices the show starts with when the player has not chosen: one of each.
    pub fn default_devices(&self) -> Vec<String> {
        self.devices.iter().map(|d| d.name.clone()).collect()
    }

    fn def(&self, name: &str) -> Option<&DeviceDef> {
        self.device(name).or(self.rack.as_ref().filter(|r| r.name == name))
    }

    /// The folder and extra variables `name` runs with: a device or the rack from its own folder
    /// when installed, else from its shared one; anything else from its own folder by name.
    pub fn host(&self, plugins: &Path, name: &str) -> (PathBuf, Vec<(String, String)>) {
        match self.def(name) {
            Some(d) => {
                let own = plugins.join(&d.folder);
                match &d.shared {
                    Some(s) if !own.is_dir() => (plugins.join(&s.folder), s.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect()),
                    _ => (own, Vec::new()),
                }
            }
            None => (plugins.join(name), Vec::new()),
        }
    }

    /// The own panel of device `name`: its `panel` file (from `root`), else the panel file in
    /// the folder it runs from; of another plugin, the panel file in its folder. None when there
    /// is none; an error when the file does not read.
    pub fn panel(&self, root: &Path, plugins: &Path, name: &str) -> Option<Result<crate::panel::Panel, String>> {
        let Some(d) = self.device(name) else {
            // Any other plugin: its own panel file, if its folder has one.
            let path = plugins.join(name).join(crate::panel::PANEL_FILE);
            return path.is_file().then(|| crate::panel::Panel::load(&path));
        };
        let path = match &d.panel {
            Some(p) => root.join(p),
            None => self.host(plugins, name).0.join(crate::panel::PANEL_FILE),
        };
        (d.panel.is_some() || path.is_file()).then(|| crate::panel::Panel::load(&path))
    }

    /// The device or rack `name` can run: its own or its shared folder is installed.
    pub fn installed(&self, plugins: &Path, name: &str) -> bool {
        self.def(name).is_some_and(|d| plugins.join(&d.folder).is_dir() || d.shared.as_ref().is_some_and(|s| plugins.join(&s.folder).is_dir()))
    }

    /// The instruments to offer from the installed plugin folders: devices by their name (when
    /// they can run) instead of their folders, without the rack and the hidden folders.
    pub fn offer(&self, folders: Vec<String>) -> Vec<String> {
        let has = |f: &str| folders.iter().any(|x| x == f);
        let can = |d: &DeviceDef| has(&d.folder) || d.shared.as_ref().is_some_and(|s| has(&s.folder));
        let skip = |f: &String| {
            self.hidden.contains(f)
                // Live FX is a rack, never an instrument or an effect plugin of its own, also
                // where a table names another rack.
                || f == DEFAULT_RACK.1
                || self.devices.iter().chain(self.rack.iter()).any(|d| d.folder == *f || d.shared.as_ref().is_some_and(|s| s.folder == *f))
        };
        let mut out: Vec<String> = folders.iter().filter(|f| !skip(f)).cloned().collect();
        out.extend(self.devices.iter().filter(|d| can(d)).map(|d| d.name.clone()));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> DeviceTable {
        serde_json::from_str(
            r#"{"devices":[
                {"name":"Keys Piano","kind":"piano","folder":"M - Keys Piano","shared":{"folder":"M - Keys","env":{"KEYS_DEVICE":"piano"}}},
                {"name":"Keys Organ","kind":"organ","folder":"M - Keys Organ","shared":{"folder":"M - Keys","env":{"KEYS_DEVICE":"organ"}}}],
              "rack":{"name":"Keys FX","kind":"fx","folder":"M - Keys FX","shared":{"folder":"M - Keys","env":{"KEYS_DEVICE":"fx"}}},
              "hidden":["M - Keys"]}"#,
        )
        .unwrap()
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rig-devices-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn no_file_no_devices_and_a_bad_file_is_an_error() {
        let d = tmp("load");
        let t = DeviceTable::load(&d).unwrap();
        assert!(t.devices.is_empty() && t.hidden.is_empty());
        assert_eq!(t.rack_name(), Some("Live FX"), "the rack Live OS ships");
        std::fs::write(d.join(DEVICES_FILE), "{ not json").unwrap();
        assert!(DeviceTable::load(&d).is_err());
        std::fs::write(d.join(DEVICES_FILE), serde_json::to_string(&table()).unwrap()).unwrap();
        assert_eq!(DeviceTable::load(&d).unwrap(), table(), "a table's own rack stays");
    }

    #[test]
    fn live_fx_is_the_rack_only_once_installed_and_is_never_offered_as_an_instrument() {
        let d = tmp("default-rack");
        let t = DeviceTable { devices: Vec::new(), rack: None, hidden: Vec::new() }.with_default_rack();
        assert!(!t.installed(&d, "Live FX"));
        std::fs::create_dir_all(d.join(DEFAULT_RACK.1)).unwrap();
        assert!(t.installed(&d, "Live FX"));
        assert_eq!(t.host(&d, "Live FX").0, d.join(DEFAULT_RACK.1));
        assert_eq!(t.offer(vec![DEFAULT_RACK.1.into(), "Synth".into()]), vec!["Synth".to_string()]);
        assert_eq!(table().offer(vec![DEFAULT_RACK.1.into()]), Vec::<String>::new(), "also beside another rack");
    }

    #[test]
    fn a_device_runs_from_its_own_folder_else_the_shared_one_with_its_variables() {
        let d = tmp("host");
        let t = table();
        std::fs::create_dir_all(d.join("M - Keys")).unwrap();
        assert_eq!(t.host(&d, "Keys Piano"), (d.join("M - Keys"), vec![("KEYS_DEVICE".into(), "piano".into())]));
        assert_eq!(t.host(&d, "Keys FX"), (d.join("M - Keys"), vec![("KEYS_DEVICE".into(), "fx".into())]));
        std::fs::create_dir_all(d.join("M - Keys Piano")).unwrap();
        assert_eq!(t.host(&d, "Keys Piano"), (d.join("M - Keys Piano"), vec![]));
        assert_eq!(t.host(&d, "Other Synth"), (d.join("Other Synth"), vec![]));
        assert!(t.installed(&d, "Keys Organ") && t.installed(&d, "Keys FX"));
        assert_eq!((t.kind("Keys Organ"), t.kind("Keys FX"), t.rack_name()), (Some("organ"), None, Some("Keys FX")));
        assert!(!DeviceTable::default().installed(&d, "Keys Piano"));
    }

    #[test]
    fn a_panel_comes_from_the_table_else_from_the_plugin_folder() {
        let d = tmp("panel");
        let mut t = table();
        let p = r#"{"prefixes":["Keys {layer} "],"first":{"name":"KEYS"}}"#;
        assert!(t.panel(&d, &d, "Keys Piano").is_none(), "no file, no own panel");
        std::fs::create_dir_all(d.join("M - Keys")).unwrap();
        std::fs::write(d.join("M - Keys").join(crate::panel::PANEL_FILE), p).unwrap();
        assert_eq!(t.panel(&d, &d, "Keys Piano").unwrap().unwrap().first.name, "KEYS", "from the folder it runs from");
        t.devices[0].panel = Some("panels/piano.json".into());
        assert!(t.panel(&d, &d, "Keys Piano").unwrap().is_err(), "a named file that is missing is an error");
        std::fs::create_dir_all(d.join("panels")).unwrap();
        std::fs::write(d.join("panels/piano.json"), p.replace("KEYS", "PIANO")).unwrap();
        assert_eq!(t.panel(&d, &d, "Keys Piano").unwrap().unwrap().first.name, "PIANO");
        assert!(t.panel(&d, &d, "Keys FX").is_none(), "the rack has no panel");
    }

    #[test]
    fn devices_are_offered_by_name_and_their_folders_and_the_rack_are_not() {
        let t = table();
        let folders = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(t.offer(folders(&["M - Keys", "OB-Xd"])), ["OB-Xd", "Keys Piano", "Keys Organ"], "the whole plugin runs both");
        assert_eq!(t.offer(folders(&["M - Keys Piano", "M - Keys FX", "OB-Xd"])), ["OB-Xd", "Keys Piano"]);
        assert_eq!(DeviceTable::default().offer(folders(&["M - Keys", "OB-Xd"])), ["M - Keys", "OB-Xd"], "no table: plain plugins");
    }

    #[test]
    fn every_device_table_in_the_extensions_folder_reads() {
        // A checkout may have none (the extensions folder is not part of every copy).
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions");
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            if e.path().join(DEVICES_FILE).is_file() {
                let t = DeviceTable::load(&e.path()).unwrap();
                assert!(!t.devices.is_empty(), "{}", e.path().display());
            }
        }
    }
}
