// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A device's own panel, described by a file instead of the code (2026-12-09, tester plan step
//! 5). Live OS draws the panel of a device plugin that answers JSON queries over the control line
//! (`hello`, `params`, `catalog`, `osc`; see `rig::s4` and docs/EXTENSIONS.md). Which parameters
//! sit on which tab, and what the four Q-Links turn on each tab, is this file:
//!
//! - `panel` in the device's entry of `devices.json` (a path from `/storage/mpc-live-os`, or
//!   absolute), else
//! - `liveos-panel.json` in the device's plugin folder.
//!
//! Without one, the device has no own panel and gets the generic plugin page.
//!
//! ```json
//! {
//!   "api": 1,
//!   "prefixes": ["Keys {layer} ", "Rotary "],
//!   "list": {"kind": "piano"},
//!   "first": {"name": "PIANO", "items": [{"type": "choice", "field": "Timbre", "title": "TIMBRE", "cols": 3}],
//!             "knobs": [["Volume", "Timbre", "KB Touch", "Dyn Comp"]]},
//!   "tabs": [{"name": "MORE", "items": [{"type": "one", "field": "Volume", "title": "LEVEL"}]}],
//!   "knobs": ["Volume", "Timbre", "KB Touch", "Dyn Comp"]
//! }
//! ```
//!
//! - `prefixes`: what the panel asks `params` for; `{layer}` is the layer the device plays.
//!   Parameters under such a prefix go by their `field`, others by their whole name.
//! - `list`: a `catalog` kind to pick sounds from on the first tab; `when` limits it to a
//!   parameter value (`{"field": "Osc Type", "is": 4}`).
//! - `first` and `tabs`: items in order. Types: `one` (by the parameter's type), `choice`
//!   (`cols`), `switches` (`fields` as `[field, label]`, `cols`), `steps`, `off_or_choice` (`on`,
//!   `choice`), `slider`, `knob` (on the Q-Links row only), and on the first tab only `drawbars`
//!   (`bars` as `[field, label, tone]`) and `oscillator` (`type_field`, `category`, `wave`,
//!   `ctrl`, from the `osc` answer).
//! - `knobs` per tab: the Q-Links' four fields, page by page; a tab without them gets the
//!   top-level four.
//! - What the plugin has and no item names lands on a MORE tab.
//! - `fields` (with `title`): a plain plugin that answers no panel questions (an LV2 in lv2vst)
//!   still gets a panel: the file says what each of its parameters is, by name, and Live OS
//!   reads them from the plugin's parameter list (2026-12-17, the setBfree organ).
//! - `look`: `"os"` draws the panel in Live OS's own design, like every other screen (a
//!   signal-flow panel only); without it the panel wears the stage instrument's material.
//!
//! Signal-flow layout (2026-12-10): when any tab has `at` (`[lane, column]`), the panel draws no
//! tab row and its tabs become tiles on a map. Lane 0 is the audio path, left to right; lane 1
//! holds what modulates or joins it. `routes` (`[choice, tab]` pairs) wires a tile to where a
//! choice sends it (an LFO set to "Filter" into FILTER). `graphic` names what the tab's display
//! draws live from its parameters (`osc`, `env`, `filter`, `lfo`, `pitch`, `arp`, `out`,
//! `drawbars`, `keys`, `perc`, `vibrato`, `rotary`, `list`, `touch`, `release`, `eq`, `comp`, `level`,
//! `drive`, `reverb`;
//! their fields are on [`Graphic`], the drawing in `ui::s4draw`). A map has no tab row, so every
//! parameter must sit on a tab with a tile. The stand-in panels are in `crates/rig/panels/`.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// The file's name in a plugin folder.
pub const PANEL_FILE: &str = "liveos-panel.json";
/// The panel file version this build reads.
pub const API: u32 = 1;

fn api() -> u32 {
    API
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Panel {
    #[serde(default = "api")]
    pub api: u32,
    /// The parameter name prefixes the panel asks for (`params` with `prefix`). `{layer}` stands
    /// for the layer the device plays; under such a prefix a parameter goes by its `field`
    /// ("Volume"), under another by its whole name ("Rotary Speed").
    #[serde(default)]
    pub prefixes: Vec<String>,
    /// A list of sounds to pick from on the first tab (`catalog` with this kind).
    #[serde(default)]
    pub list: Option<List>,
    /// The first tab: its items fill the page beside the list, the drawbars or the oscillator.
    pub first: Tab,
    /// The other tabs, in order. What the plugin has and no tab names goes on MORE.
    #[serde(default)]
    pub tabs: Vec<Tab>,
    /// What the Q-Links turn on a tab that names none.
    #[serde(default)]
    pub knobs: [String; 4],
    /// Where a modulation goes, by the choice its destination parameter shows: `[choice, tab]`
    /// (`["Filter", "FILTER"]`), for the wires of a signal-flow panel.
    #[serde(default)]
    pub routes: Vec<(String, String)>,
    /// What Q1-Q3 turn on Simple's Play page (docs/simple-mode.md) when the sound has no quick
    /// page of its own: the three a player reaches for while playing. Q4 there is the level.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hero: Vec<String>,
    /// How the panel looks: "os" draws it in Live OS's own design (docs/design-system.md), the
    /// way the rest of the screens look; empty wears the stage instrument's material.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub look: String,
    /// The panel's title, for a plugin that does not say its name (`fields`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// For a plain plugin that answers no panel questions (an LV2 plugin in lv2vst, any VST2):
    /// what each of its parameters is, by its name. Live OS then answers `params` itself from the
    /// plugin's parameter list ([`crate::s4::plain_params`]); the plugin needs no code for it.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub fields: std::collections::BTreeMap<String, Field>,
}

/// A plain plugin's parameter as the panel file describes it (`Panel::fields`). Its host value
/// runs 0..=1 over the steps: a choice's choices, a switch's off and on, an int's `min..=max`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Field {
    /// bool, choice or int.
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    #[serde(default)]
    pub min: f32,
    #[serde(default)]
    pub max: f32,
}

/// The tab name `knob_pages` answers with the hero knobs (no panel tab can be called this).
pub const PLAY_TAB: &str = "\u{1}play";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Tab {
    pub name: String,
    #[serde(default)]
    pub items: Vec<Item>,
    /// What the four Q-Links turn on this tab, page by page (Page buttons flip).
    #[serde(default)]
    pub knobs: Vec<[String; 4]>,
    /// On a signal-flow panel, the tab's place on the map: `[lane, column]`, lane 0 the audio
    /// path, lane 1 what modulates it. A panel where any tab has one draws its tabs as the map.
    #[serde(default)]
    pub at: Option<[i32; 2]>,
    /// What the tab's display draws, live from its parameters.
    #[serde(default)]
    pub graphic: Option<Graphic>,
}

/// A tab's live display: which parameters draw it. `src/s4draw.rs` in the screen draws them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Graphic {
    /// The oscillator: its wave, or its FM operators. Its settings come from the first tab's
    /// `oscillator` item, or, without one, from these fields (each a choice parameter).
    Osc {
        #[serde(default, rename = "type_field")]
        ty: Option<String>,
        #[serde(default)]
        category: Option<String>,
        #[serde(default)]
        wave: Option<String>,
        #[serde(default)]
        ctrl: Option<String>,
    },
    /// An envelope: attack, decay, release (and the level it holds at, `sustain`, where it has
    /// one); a signed amount, a velocity switch and where it goes when it modulates something.
    Env {
        attack: String,
        decay: String,
        release: String,
        #[serde(default)]
        sustain: Option<String>,
        #[serde(default)]
        amount: Option<String>,
        #[serde(default)]
        dest: Option<String>,
    },
    /// A filter's curve from its type, cutoff and resonance; `env` sweeps a second curve.
    Filter {
        on: String,
        kind: String,
        cutoff: String,
        resonance: String,
        #[serde(default)]
        env: Option<String>,
    },
    Lfo { shape: String, rate: String, amount: String, dest: String },
    /// Pitch over time: a glide between two notes, then the vibrato after its delay.
    Pitch { mode: String, glide: String, vibrato: String, vib_rate: String, vib_depth: String, vib_delay: String },
    /// The notes an arpeggiator plays from a chord.
    Arp {
        on: String,
        direction: String,
        range: String,
        rate: String,
        #[serde(default)]
        steps: Option<String>,
    },
    /// Level, pan and the keyboard zone the layer plays.
    Out {
        level: String,
        #[serde(default)]
        pan: Option<String>,
        zone: String,
    },
    /// The first tab's drawbars, as a registration; `model` names the organ they voice.
    Drawbars {
        #[serde(default)]
        model: Option<String>,
    },
    /// A held note on keys that switch at once: the click at the start, the tail after key up
    /// (`sustain`), and the octave it plays in.
    Keys {
        #[serde(default)]
        click: Option<String>,
        #[serde(default)]
        sustain: Option<String>,
        #[serde(default)]
        octave: Option<String>,
    },
    /// A scanner vibrato or chorus: `kind` names V1..V3 / C1..C3.
    Vibrato { on: String, kind: String },
    /// Single-trigger percussion: a 2nd or 3rd harmonic that dies away, fast or slow, soft or not.
    Perc { on: String, third: String, fast: String, soft: String },
    /// The first tab's sound list: a piano's outline on the tile (a keyboard's with `look`
    /// "keys"), the sound playing as its value.
    List {
        #[serde(default)]
        look: Option<String>,
    },
    /// How hard a key must be struck for how loud: the touch curve `touch` names (Heavy,
    /// Medium, Light), and the octave the keys play in.
    Touch {
        touch: String,
        #[serde(default)]
        octave: Option<String>,
    },
    /// A struck note dying away, and what key up does: the damper stops it, `soft` slows that,
    /// `sustain` lets it ring; `res` adds the strings ringing along.
    Release {
        sustain: String,
        #[serde(default)]
        soft: Option<String>,
        #[serde(default)]
        res: Option<String>,
    },
    /// A tone setting (Soft, Mid, Bright, Dyno 1, Dyno 2) as a frequency curve.
    Eq { timbre: String },
    /// A compressor's in-to-out curve; `amount` names Off, 1, 2, 3.
    Comp { amount: String },
    /// An output level as a bar filled to the control's value; `note` says what it is, where
    /// the control is not the sound's output level.
    Level {
        level: String,
        #[serde(default)]
        note: Option<String>,
    },
    /// An overdrive's in-to-out curve: `amount` bends it, `on` (a switch) lets it act at all.
    Drive {
        amount: String,
        #[serde(default)]
        on: Option<String>,
    },
    /// A reverb's tail after a struck note: `amount` how loud and how long it rings.
    Reverb { amount: String },
    /// A rotary speaker: horn and drum turning at `speed` (Slow/Fast/Stop), the mic and drive.
    Rotary {
        speed: String,
        #[serde(default)]
        drive: Option<String>,
        #[serde(default)]
        mic: Option<String>,
        #[serde(default)]
        stop: Option<String>,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct List {
    /// The `catalog` kind ("piano", "sample").
    pub kind: String,
    /// Only while this parameter has this plain value (the oscillator plays samples).
    #[serde(default)]
    pub when: Option<When>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct When {
    pub field: String,
    pub is: f32,
}

/// What a tab holds, in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Item {
    /// A parameter by its type: choices as buttons, a switch as one button, a number as a slider.
    One { field: String, title: String },
    /// Choices as buttons in `cols` columns.
    Choice { field: String, title: String, cols: i32 },
    /// Switches side by side: `[field, label]` pairs.
    Switches {
        title: String,
        fields: Vec<(String, String)>,
        #[serde(default)]
        cols: Option<i32>,
    },
    /// A stepped number as one button per step.
    Steps {
        field: String,
        title: String,
        #[serde(default = "seven")]
        cols: i32,
    },
    /// One row: Off, then each choice of `choice` (a switch and its type, as a vibrato).
    OffOrChoice { title: String, on: String, choice: String, cols: i32 },
    /// Drawbars: `[field, label, tone]`, tone 0 brown, 1 white, 2 black.
    Drawbars { bars: Vec<(String, String, i32)> },
    /// Type chips, categories and waves from the plugin's `osc` answer, and the control slider.
    Oscillator {
        #[serde(rename = "type_field")]
        ty: String,
        category: String,
        wave: String,
        ctrl: String,
    },
    /// A number as a slider.
    Slider { field: String, title: String },
    /// A setting the Q-Links row turns, with no control of its own on the page (a signal-flow
    /// section, where the four Q-Links sit under every section).
    Knob { field: String, title: String },
}

fn seven() -> i32 {
    7
}

impl Item {
    /// The parameter fields the item shows.
    pub fn fields(&self) -> Vec<&str> {
        match self {
            Item::One { field, .. } | Item::Choice { field, .. } | Item::Steps { field, .. } | Item::Slider { field, .. } | Item::Knob { field, .. } => vec![field],
            Item::Switches { fields, .. } => fields.iter().map(|(f, _)| f.as_str()).collect(),
            Item::OffOrChoice { on, choice, .. } => vec![on, choice],
            Item::Drawbars { bars } => bars.iter().map(|(f, _, _)| f.as_str()).collect(),
            Item::Oscillator { ty, category, wave, ctrl } => vec![ty, category, wave, ctrl],
        }
    }
}

impl Panel {
    /// The panel in `path`. A file of a later version or that does not read is an error.
    pub fn load(path: &Path) -> Result<Panel, String> {
        let t = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Panel::parse(&t).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Panel, String> {
        let p: Panel = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if p.api > API {
            return Err(format!("panel api {} (this build reads {API})", p.api));
        }
        Ok(p)
    }

    /// The prefixes for `layer`, each with whether its parameters go by their field.
    pub fn prefixes(&self, layer: &str) -> Vec<(String, bool)> {
        self.prefixes.iter().map(|p| (p.replace("{layer}", layer), p.contains("{layer}"))).collect()
    }

    /// The oscillator item, if the first tab has one.
    pub fn oscillator(&self) -> Option<&Item> {
        self.first.items.iter().find(|i| matches!(i, Item::Oscillator { .. }))
    }

    /// The oscillator's type, category, wave and control fields: the first tab's `oscillator`
    /// item's, else an `osc` graphic's that names them all.
    pub fn osc_fields(&self) -> Option<(String, String, String, String)> {
        if let Some(Item::Oscillator { ty, category, wave, ctrl }) = self.oscillator() {
            return Some((ty.clone(), category.clone(), wave.clone(), ctrl.clone()));
        }
        std::iter::once(&self.first).chain(&self.tabs).find_map(|t| match &t.graphic {
            Some(Graphic::Osc { ty: Some(t), category: Some(c), wave: Some(w), ctrl: Some(k) }) => Some((t.clone(), c.clone(), w.clone(), k.clone())),
            _ => None,
        })
    }

    pub fn has_drawbars(&self) -> bool {
        self.first.items.iter().any(|i| matches!(i, Item::Drawbars { .. }))
    }

    /// What the four Q-Links turn on tab `tab` ("" or the first tab's name for the first), page
    /// by page; never empty.
    pub fn knob_pages(&self, tab: &str) -> Vec<[String; 4]> {
        if tab == PLAY_TAB && !self.hero.is_empty() {
            let h = |i: usize| self.hero.get(i).cloned().unwrap_or_default();
            return vec![[h(0), h(1), h(2), String::new()]];
        }
        let t = if tab.is_empty() || tab == self.first.name { Some(&self.first) } else { self.tabs.iter().find(|t| t.name == tab) };
        match t {
            Some(t) if !t.knobs.is_empty() => t.knobs.clone(),
            _ => vec![self.knobs.clone()],
        }
    }

    /// Whether the panel draws its tabs as a signal-flow map.
    pub fn is_flow(&self) -> bool {
        std::iter::once(&self.first).chain(&self.tabs).any(|t| t.at.is_some())
    }

    /// Every field some item names (MORE takes the rest).
    pub fn named_fields(&self) -> Vec<String> {
        std::iter::once(&self.first)
            .chain(&self.tabs)
            .flat_map(|t| t.items.iter().flat_map(|i| i.fields()))
            .map(String::from)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: &str = r#"{"prefixes":["Keys {layer} ","Rotary "],
      "first":{"name":"KEYS","items":[{"type":"choice","field":"Timbre","title":"TIMBRE","cols":3}],
               "knobs":[["Volume","Timbre","",""],["A","B","C","D"]]},
      "tabs":[{"name":"MORE","items":[{"type":"switches","title":"X","fields":[["S","Sustain"]]}]}],
      "knobs":["Volume","Timbre","Touch","Comp"]}"#;

    #[test]
    fn a_panel_names_its_prefixes_tabs_and_knob_pages() {
        let p = Panel::parse(P).unwrap();
        assert_eq!(p.api, API);
        assert_eq!(p.prefixes("B"), [("Keys B ".to_string(), true), ("Rotary ".to_string(), false)]);
        assert_eq!(p.knob_pages("").len(), 2);
        assert_eq!(p.knob_pages("KEYS")[1][0], "A");
        assert_eq!(p.knob_pages("MORE"), [["Volume", "Timbre", "Touch", "Comp"].map(String::from)], "a tab without knobs gets the main four");
        assert_eq!(p.knob_pages("LATER")[0][2], "Touch");
        assert_eq!(p.named_fields(), ["Timbre", "S"]);
    }

    #[test]
    fn a_later_version_or_a_typo_is_an_error() {
        assert!(Panel::parse(&P.replace("\"prefixes\"", "\"api\":2,\"prefixes\"")).unwrap_err().contains("api 2"));
        assert!(Panel::parse(&P.replace("\"switches\"", "\"switchez\"")).is_err());
    }

    #[test]
    fn the_stand_in_device_panels_read() {
        for k in ["piano", "organ", "synth"] {
            let p = Panel::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("panels/{k}.json"))).unwrap();
            assert!(!p.prefixes.is_empty(), "{k}");
            // The Play page's hero knobs are fields the panel knows.
            assert_eq!(p.hero.len(), 3, "{k}: three hero knobs");
            let mut known = p.named_fields();
            known.extend(std::iter::once(&p.first).chain(&p.tabs).flat_map(|t| t.knobs.iter().flatten().cloned()));
            for f in &p.hero {
                assert!(known.contains(f), "{k}: hero {f} is no field of the panel");
            }
            assert_eq!(p.knob_pages(PLAY_TAB)[0][..3], p.hero[..], "{k}");
        }
    }
}
