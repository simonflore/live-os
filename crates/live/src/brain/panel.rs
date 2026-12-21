// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! A sound's own panel: plugin skins and native device panels.

use super::*;

impl Brain {
    /// A plugin's skin, read once.
    pub(super) fn skin_of(&mut self, plugin: &str) -> Option<(PathBuf, Arc<Skin>)> {
        let folder = self.host_of(plugin).0;
        let skin = self.skins.entry(folder.clone()).or_insert_with(|| skin::load(&folder).map(Arc::new)).clone()?;
        Some((folder, skin))
    }

    /// The plugin has a panel of its own: a device, or a plugin with a panel file in its folder.
    pub(super) fn has_own_panel(&self, plugin: &str) -> bool {
        if self.devtab.kind(plugin).is_some() {
            return true;
        }
        let file = self.host_of(plugin).0.join(rig::panel::PANEL_FILE);
        *self.panel_seen.borrow_mut().entry(file.clone()).or_insert_with(|| file.is_file())
    }

    pub(super) fn has_skin(&self, plugin: &str) -> bool {
        let folder = self.host_of(plugin).0;
        if let Some(s) = self.skins.get(&folder) {
            return s.is_some();
        }
        *self.skin_seen.borrow_mut().entry(folder.clone()).or_insert_with(|| skin::skin_dir(&folder).is_some())
    }

    /// Opens the panel of what the Sound page edits on page `tab`, or closes it.
    pub(super) fn open_panel(&mut self, tab: Option<usize>, h: &mut dyn Hosts, o: &mut dyn Out) {
        self.s4 = None;
        if self.message.starts_with("Panel: ") {
            self.message.clear();
        }
        if let (Some(_), Some(slot)) = (tab, self.sel_slot()) {
            if let Some(p) = self.open_s4(slot, h) {
                self.s4 = Some(p);
                self.panel = None;
                self.page = 0;
                self.refresh(h);
                self.pad_lights(o);
                self.changed = true;
                return;
            }
        }
        let opened = match (tab, self.sel_slot(), self.sel_plugin()) {
            (Some(tab), Some(slot), Some(plugin)) => self.skin_of(&plugin).filter(|(_, sk)| tab < sk.tabs.len()).map(|(folder, skin)| Panel { slot, folder, skin, tab, params: Vec::new() }),
            _ => None,
        };
        if tab.is_some() && opened.is_none() && !self.message.starts_with("Panel: ") {
            self.message = "This sound has no panel".into();
        }
        self.panel = opened;
        self.page = 0;
        self.refresh(h);
        self.pad_lights(o);
        self.changed = true;
    }

    /// The own panel for the sound in `slot`, when its plugin answers queries and has a panel
    /// file (`rig::panel`): a device's, or one in the plugin's folder.
    pub(super) fn open_s4(&mut self, slot: usize, h: &mut dyn Hosts) -> Option<devpanel::S4Panel> {
        let plugin = self.sel_plugin()?;
        if self.on_chain() || !self.has_own_panel(&plugin) {
            return None;
        }
        let root = self.paths.sounds.parent().unwrap_or(Path::new(".")).to_path_buf();
        let panel = match self.devtab.panel(&root, &self.paths.plugins, &plugin)? {
            Ok(p) => p,
            Err(e) => {
                self.message = format!("Panel: {e}");
                return None;
            }
        };
        let hello = match h.call(slot, Req::Query { q: r#"{"q":"hello"}"#.into() }) {
            Some(Resp::Answer { json }) => devpanel::hello(&json),
            _ => None,
        };
        let plain = hello.is_none();
        let (kind, layer) = match hello {
            Some(kl) => kl,
            // A plain plugin: its panel file says what its parameters are, and its title.
            None if !panel.fields.is_empty() => (if panel.title.is_empty() { plugin.clone() } else { panel.title.clone() }, String::new()),
            None => return None,
        };
        // The sound's own layer, from its state: a device plays the layer its sound asks for.
        let layer = Some(())
            .filter(|_| !plain)
            .and_then(|_| self.sel_layer())
            .and_then(|l| l.state.chunk.as_ref().map(|c| String::from_utf8_lossy(c).into_owned()))
            .and_then(|t| t.lines().find_map(|l| l.strip_prefix("layer=").map(|x| x.trim().to_string())))
            .filter(|l| !l.is_empty())
            .unwrap_or(layer);
        Some(devpanel::S4Panel { slot, view: rig::proto::S4View { kind, layer, panel, ..Default::default() }, cat_pick: None, osc: None, tab: String::new(), ticks: [0; 4], plain })
    }

    pub(super) fn ask(h: &mut dyn Hosts, s: usize, q: serde_json::Value) -> Option<String> {
        match h.call(s, Req::Query { q: q.to_string() })? {
            Resp::Answer { json } => Some(json),
            _ => None,
        }
    }

    /// Answers a panel question for a plain plugin, which answers none itself: `params` from its
    /// parameter list and the panel file's `fields`; nothing else (it has no lists to pick from).
    fn ask_plain(h: &mut dyn Hosts, s: usize, fields: &std::collections::BTreeMap<String, rig::panel::Field>, q: &serde_json::Value) -> Option<String> {
        if q["q"] != "params" {
            return None;
        }
        let Some(Resp::Info { num_params, .. }) = h.call(s, Req::Info) else { return None };
        let Some(Resp::Params { params }) = h.call(s, Req::Params { first: 0, count: num_params }) else { return None };
        let list = params.iter().map(|p| (p.index, p.name.as_str(), p.value, p.display.as_str()));
        Some(rig::s4::plain_params(fields, list, q["prefix"].as_str().unwrap_or("")))
    }

    /// Reads a native panel's parameters and lists, and sets its Q-Links; false when it closed.
    pub(super) fn refresh_s4(&mut self, s: usize, h: &mut dyn Hosts) -> bool {
        let Some(mut p) = self.s4.take() else { return false };
        if p.slot != s {
            // The selection moved: the panel follows when the new sound is a device too.
            let hero = p.tab == rig::panel::PLAY_TAB;
            match self.open_s4(s, h) {
                Some(n) if hero && n.view.panel.hero.is_empty() => return false,
                Some(n) => p = n,
                None => return false,
            }
            if hero {
                p.tab = rig::panel::PLAY_TAB.into();
            }
            self.page = 0;
        }
        let cat_pick = p.cat_pick;
        let with_list = !std::mem::take(&mut self.s4_params_only);
        if p.plain {
            let fields = p.view.panel.fields.clone();
            devpanel::read(&mut p.view, cat_pick, &mut p.osc, with_list, |q| Self::ask_plain(h, s, &fields, &q));
            // What it plays: its program (an organ's registration), the way a device names its sound.
            if let Some(Resp::Info { program_name, .. }) = h.call(s, Req::Info) {
                p.view.playing = program_name;
            }
        } else {
            devpanel::read(&mut p.view, cat_pick, &mut p.osc, with_list, |q| Self::ask(h, s, q));
        }
        // The Q-Links: the tab's page of four (kept across refreshes, back to the first on a
        // new panel or tab).
        let pages = p.view.panel.knob_pages(&p.tab);
        self.pages = pages.len();
        self.page = self.page.min(pages.len() - 1);
        self.knobs = pages[self.page]
            .iter()
            .map(|f| match devpanel::find(&p.view.params, f) {
                Some(q) => KnobView { name: q.field.clone(), display: q.display.clone(), value: q.value, keep: false, source: String::new() },
                None => KnobView::default(),
            })
            .collect();
        self.s4 = Some(p);
        self.changed = true;
        true
    }

    /// Picks a piano or sample on the native panel's layer; the plugin fetches it if needed.
    pub(super) fn s4_pick(&mut self, id: &str, h: &mut dyn Hosts, o: &mut dyn Out) {
        let Some((list, layer)) = self.s4.as_ref().and_then(|p| Some((p.view.panel.list.as_ref()?.kind.clone(), p.view.layer.clone()))) else { return };
        let list = list.as_str();
        let Some(s) = self.edit_slot(h, o) else { return };
        if let Some(a) = Self::ask(h, s, serde_json::json!({"q": "pick", "kind": list, "layer": layer, "id": id})) {
            if !a.contains("\"ok\":true") {
                self.message = serde_json::from_str::<serde_json::Value>(&a).ok().and_then(|v| v["error"].as_str().map(String::from)).unwrap_or_else(|| "Could not pick that".into());
            }
        }
        self.after_edit(s, h);
        self.refresh(h);
    }

    /// The panel's Q-Links and values; false when it closed (another sound without a skin).
    pub(super) fn refresh_panel(&mut self, s: usize, h: &mut dyn Hosts) -> bool {
        let follow = match &self.panel {
            Some(p) if p.slot == s => None,
            Some(p) => Some(p.tab),
            None => return false,
        };
        if let Some(tab) = follow {
            // The selection moved: the panel follows when the new sound has one.
            let reopened = self.sel_plugin().and_then(|pl| self.skin_of(&pl)).map(|(folder, skin)| {
                let tab = if tab < skin.tabs.len() { tab } else { 0 };
                Panel { slot: s, folder, skin, tab, params: Vec::new() }
            });
            if reopened.is_none() {
                self.panel = None;
                return false;
            }
            self.panel = reopened;
            self.page = 0;
        }
        let Some(p) = &self.panel else { return false };
        let banks = p.skin.tabs.get(p.tab).map_or(0, |t| t.banks.len());
        self.pages = banks.max(1);
        self.page = self.page.min(self.pages - 1);
        self.read_panel(s, h);
        true
    }

    /// Reads the values the panel's page shows and its bank's knobs.
    pub(super) fn read_panel(&mut self, s: usize, h: &mut dyn Hosts) {
        let Some(p) = &self.panel else { return };
        let Some(tab) = p.skin.tabs.get(p.tab) else { return };
        let want = tab.params();
        let bank = tab.banks.get(self.page).copied().unwrap_or([None; 4]);
        let mut got: Vec<PanelParam> = Vec::new();
        if let (Some(&lo), Some(&hi)) = (want.first(), want.last()) {
            if let Some(Resp::Params { params }) = h.call(s, Req::Params { first: lo.max(0), count: hi - lo.max(0) + 1 }) {
                got = params
                    .into_iter()
                    .filter(|q| want.binary_search(&q.index).is_ok())
                    .map(|q| PanelParam { index: q.index, display: show(&q.display, &q.label), name: q.name, value: q.value })
                    .collect();
            }
        }
        self.knobs = bank
            .iter()
            .map(|k| match k.and_then(|i| got.iter().find(|q| q.index == i)) {
                Some(q) => KnobView { name: q.name.clone(), display: q.display.clone(), value: q.value, keep: false, source: String::new() },
                None => KnobView::default(),
            })
            .collect();
        if let Some(p) = self.panel.as_mut() {
            p.params = got;
        }
        self.changed = true;
    }

    /// A Q-Link on a native device panel: a stepped setting (choice, switch, drawbar) moves one
    /// setting per `TICKS_PER_STEP` ticks, anything else as on any page. The panel is read again,
    /// so its sliders and the Q-Link badges stay in step.
    pub(super) fn s4_knob(&mut self, knob: u8, index: i32, ticks: i32, h: &mut dyn Hosts, o: &mut dyn Out) {
        let Some(p) = self.s4.as_mut() else {
            return;
        };
        let Some(q) = p.view.params.iter().find(|q| q.index == index).cloned() else {
            return;
        };
        if let Some(n) = q.steps() {
            let per = if self.shift {
                1
            } else {
                devpanel::TICKS_PER_STEP
            };
            let acc = &mut p.ticks[knob as usize - 1];
            // A turn back the other way starts counting afresh.
            if acc.signum() * ticks.signum() < 0 {
                *acc = 0;
            }
            *acc += ticks;
            let steps = *acc / per;
            *acc %= per;
            if steps == 0 {
                return;
            }
            let to = (q.step_now() + steps).clamp(0, n);
            if to == q.step_now() {
                return;
            }
            let plain = if q.kind == "int" {
                q.min + to as f32
            } else {
                to as f32
            };
            self.touched = knob;
            return self.panel_set(index, q.value_for(plain), h, o);
        }
        let Some(s) = self.edit_slot(h, o) else {
            return;
        };
        let old = if self.morph_watch(index) { param_value(h, s, index) } else { None };
        if let Some(param) = self.nudge(knob, s, index, ticks, KNOB_STEP, h) {
            if let Some(old) = old {
                self.morph_edit(index, old, param.value);
            }
            self.touched = knob;
            self.after_edit(s, h);
            self.s4_params_only = true; // a Q-Link turned: not the sample list again
            self.refresh(h);
        }
    }

    /// A control on a skin panel touched: the Q-Links take the bank of four that holds it (as a
    /// change to it does), so any control on the page can be reached by the knobs.
    pub(super) fn panel_focus(&mut self, param: i32, h: &mut dyn Hosts) {
        let Some(b) = self.panel.as_ref().and_then(|p| p.skin.tabs.get(p.tab)).and_then(|t| t.bank_of(param)) else { return };
        if b != self.page {
            self.page = b;
            if let Some(s) = self.sel_slot() {
                self.read_panel(s, h);
            }
        }
    }

    /// Sets a parameter from the panel; the Q-Links move to the bank that holds it.
    pub(super) fn panel_set(&mut self, param: i32, value: f32, h: &mut dyn Hosts, o: &mut dyn Out) {
        if self.s4.is_some() {
            let Some(s) = self.edit_slot(h, o) else { return };
            self.set_edited(s, param, value, h);
            self.after_edit(s, h);
            self.s4_params_only = true;
            self.refresh(h);
            return;
        }
        let Some(bank) = self.panel.as_ref().map(|p| p.skin.tabs.get(p.tab).and_then(|t| t.bank_of(param))) else { return };
        let Some(s) = self.edit_slot(h, o) else { return };
        self.set_edited(s, param, value, h);
        if let Some(b) = bank {
            self.page = b;
        }
        self.after_edit(s, h);
        self.refresh(h);
    }
}
