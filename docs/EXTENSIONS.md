# Extensions

Status: 2026-12-09. Contract `api = 1`: setlist and library extensions, and two plain files for plugins
(devices, plugin variables). Plugin panels and MIDI device profiles are planned and described at the end.

Ours: what is personal to one player or a small group (a band app, an importer for one instrument) lives outside
Live OS, as an extension. An extension is a folder on the MPC's drive and talks to Live OS through a command and
JSON, never linked code. So a private extension keeps its own licence, a broken one cannot take the sound down,
and it can be written in any language.

## The folder

`/storage/mpc-live-os/extensions/<name>/extension.toml`:

```toml
name = "Band app"            # shown on screen ("SET · BAND APP")
version = "1.0"
api = 1                      # the contract version; an extension with another one is skipped
provides = ["setlist", "library"]
command = "bin/band-app"     # relative to the folder, executable
```

Anything else the extension needs (a key, its settings) stays in its own folder. Live OS reads only
`extension.toml` and runs `command`. Extensions are looked at by folder name; the first one that provides what is
asked for is used. `$MPC_EXTENSIONS_DIR` points elsewhere for tests.

## Running the command

- The working directory is the extension's folder, and `LIVEOS_EXTENSION_DIR` holds its path.
- Exit 0 means the answer is on stdout, as JSON. Anything else is a failure: the last non-empty line on stderr is
  shown on the screen as `<name>: <line>`. Never print a key or token there.
- A command that has not finished after 30 s is stopped.
- The command may use the network. Live OS keeps the last good set when a call fails, so a gig works offline.

## setlist

`command fetch --today YYYY-MM-DD [--wanted W]`

- stdin: the cached set as JSON, or nothing when there is none. A source can keep it while it is still current (a
  gig past midnight keeps its setlist).
- `--wanted`: what the player asked for: an id or a name, as the source understands it. `upcoming:` means the next
  upcoming set, whatever is cached. Without it, the source chooses.
- stdout: one set (below).

A setlist file wins over any extension: `/storage/mpc-live-os/setlist.txt` (or `.json`), written by hand, format
in `crates/setlist/src/file.rs`.

## library

`command list setlists|groups|songs --today YYYY-MM-DD`

stdout: the shelf's items in the order to show them, `[{"id": "...", "name": "...", "info": "..."}]`. `info` is one
short line (a date, "Medley · 9"). Picking an item calls `fetch --wanted <id>`, so an id is whatever `fetch`
understands.

## The set

The JSON form of `setlist::Set` (`crates/setlist/src/model.rs`), `format` 1. A shortened example:

```json
{
  "format": 1, "setlist_id": "wedding-20-dec", "name": "Wedding 20 Dec", "date": "2026-12-20",
  "medley_mode": false, "device": "",
  "entries": [
    { "kind": "song", "entry_id": "e-1", "song_id": "opening-song", "title": "Opening Song",
      "key": "C#m", "tempo": 128.0, "meter": {"beats": 4, "unit": 4}, "count_in_bars": 2, "end_rule": "stop",
      "steps": [ {"step_id": "verse", "name": "Verse", "program": null} ],
      "step_sequence": ["verse", "verse"],
      "program": null, "chords": "[Verse]\nC#m A E B x2", "section_marker": "SET 1",
      "group": null, "medley_override": null },
    { "kind": "note", "note_id": "n-1", "text": "Break", "note_kind": "break", "break_seconds": 900 }
  ]
}
```

- `song_id` and `step_id` are the keys Live OS saves sounds under: keep them stable when the order changes.
  `entry_id` tells two placements of one song apart.
- `step_sequence` is the order steps are played in; a step can repeat.
- `program` (per step, or per song without steps): a program change for an outside instrument,
  `{"label": "A:13", "wire": {"channel": 2, "msb": 0, "lsb": 1, "pc": 12}}`.
- `group`: `{"id", "instance_id", "name", "kind": "medley"|"bundle"}`. A medley runs through; breaks and cue
  cards (`note_kind` `break`, `cue`) stop it.

### Chord charts

`chords` is a chords-only chart, lines split by `\n`: `[Section]`, `[[step]]` (skipped), `[×N]` … `[/×]` (a
repeated group), `# comment`, `{column_break}` or `{colb}`, an empty line (a gap), else chords separated by
spaces with `xN` repeat counts (drawn `×N`).

## Devices and FX racks: `devices.json`

`/storage/mpc-live-os/devices.json` (`crates/rig/src/devices.rs`) says which plugins run as single-layer
devices (always loaded, one instance per sound that needs one, while Live OS does the layering) and which plugin
is the FX rack. Without it there are no devices and no racks: every plugin is an ordinary instrument and the
built-in reverb and delay are the FX.

```json
{
  "devices": [
    {"name": "Keys Piano", "kind": "piano", "folder": "Maker - VST - Keys Piano",
     "shared": {"folder": "Maker - VST - Keys", "env": {"KEYS_DEVICE": "piano"}}}
  ],
  "rack": {"name": "Keys FX", "kind": "fx", "folder": "Maker - VST - Keys FX"},
  "hidden": ["Maker - VST - Keys"]
}
```

A device runs from its own `folder` when installed, else from the `shared` folder with those variables set.
`hidden` folders are never offered as instruments. `panel` (optional) names the device's panel file, from
`/storage/mpc-live-os` or absolute.

## Device panels: `liveos-panel.json`

A device whose plugin answers JSON queries over the control line (`hello`, `params`, `catalog`, `pick`, `osc`;
`crates/rig/src/s4.rs` reads the answers, `crates/rig/src/s4demo.rs` is a stand-in that answers them all) gets a panel Live OS draws itself, with big buttons, drawbars that
follow the finger and the Q-Links following the tab. What goes on which tab is a file
(`crates/rig/src/panel.rs`): the device's `panel` in `devices.json`, else `liveos-panel.json` in the plugin
folder it runs from. Without either the device gets the generic plugin page.

The query call: `effVendorSpecific` with index `0x53345131` ("S4Q1"), value the buffer's size and ptr a
buffer holding the question as UTF-8 JSON. The plugin writes its JSON answer into the same buffer and returns
its length; a length at or over the size asks for a bigger buffer (`crates/vst2/src/plugin.rs`, `query`).
0 means it does not answer. `{"q":"hello"}` answers `{"ok":true,"version":1,"device":"Piano","device_layer":"A"}`
(`device` null: no native panel). Live OS asks only from the control thread, never the audio thread.

```json
{
  "api": 1,
  "prefixes": ["Keys {layer} ", "Rotary "],
  "list": {"kind": "piano"},
  "first": {"name": "PIANO",
            "items": [{"type": "choice", "field": "Timbre", "title": "TIMBRE", "cols": 3}],
            "knobs": [["Volume", "Timbre", "KB Touch", "Dyn Comp"]]},
  "tabs": [{"name": "MORE", "items": [{"type": "one", "field": "Volume", "title": "LEVEL"}]}],
  "knobs": ["Volume", "Timbre", "KB Touch", "Dyn Comp"]
}
```

- `prefixes`: what the panel asks `params` for; `{layer}` is the layer the device plays, and parameters under
  such a prefix go by their `field`, others by their whole name.
- `list`: a `catalog` kind to pick sounds from on the first tab; `when` limits it to a parameter value
  (`{"field": "Osc Type", "is": 4}`).
- `first` and `tabs`: items in order. Types: `one` (by the parameter's type), `choice` (`cols`), `switches`
  (`fields` as `[field, label]`, `cols`), `steps`, `off_or_choice` (`on`, `choice`: an Off button and the
  choices), `slider`, and on the first tab only `drawbars` (`bars` as `[field, label, tone]`) and `oscillator`
  (`type_field`, `category`, `wave`, `ctrl`, from the `osc` answer).
- `knobs` per tab: the Q-Links' four fields, page by page; a tab without them gets the top-level four.
- What the plugin has and no item names lands on a MORE tab.

### Signal-flow panels (status 2026-12-10)

Ours: an instrument reads best as its architecture. A panel where any tab has `at` draws no tab row; its tabs
are tiles on a map instead. All three stand-in panels in `crates/rig/panels/` are maps:

- Synth: KEYS ▸ OSC ▸ FILTER ▸ AMP ▸ OUT, with ARP, MOD ENV, FILTER ENV and LFO under them.
- Organ: KEYS ▸ DRAWBARS ▸ VIBRATO ▸ ROTARY ▸ OUT, with PERCUSSION joining at the drawbars. The drawbars stay
  under the map with their Q badges; beside them the tone they add up to, the model and a Q-Link Page key.
- Piano: TOUCH ▸ PIANO (the sound list, filling the space under the map) ▸ TIMBRE ▸ DYN COMP ▸ OUT, with
  PEDAL (sustain, soft release, string resonance, pedal noise) under the sounds.

The file:

- `at`: `[lane, column]`. Lane 0 is the audio path, left to right with arrows; lane 1 holds what modulates or
  joins it, wired up into the tile above, or where its destination routes it.
- `routes` (top level): `[choice, tab]` pairs: an LFO set to "Filter" wires into FILTER.
- `graphic`: what the tab's display draws live from its parameters (`crates/ui/src/s4draw.rs`): `osc` (the
  wave with the control at 0 faint behind it, or the FM operators), `env` (`attack`, `decay`, `release`,
  `amount`, `dest`), `filter` (`on`, `kind`, `cutoff`, `resonance`, `env`: a faint second curve where the
  envelope takes it), `lfo`, `pitch` (glide and vibrato), `arp`, `out` (`level`, `pan` optional, `zone`:
  keyboard zones); for the organ `drawbars` (`model`; the tile shows the bars and the registration, the
  display the sines they add up to), `keys` (`click`, `sustain`, `octave`), `perc` (`on`, `third`, `fast`,
  `soft`), `vibrato` (`on`, `kind`), `rotary` (`speed`, `drive`, `mic`, `stop`: horn and drum); for the
  piano `list` (the first tab's sounds), `touch` (`touch`, `octave`: the velocity curves), `release`
  (`sustain`, `soft`, `res`), `eq` (`timbre`), `comp` (`amount`).
- A tap on a tile opens its section and puts its `knobs` page on the Q-Links; the section shows the four as
  a row in their order on the instrument, with a Page key when there are more.
- Item type `knob`: a setting on the Q-Links row only, with no key of its own on the page.
- A map has no tab row, so every parameter must be on a tab with a tile: a MORE tab made for a parameter no
  tab names has no tile (`every_tab_of_a_signal_flow_panel_has_a_tile` checks the stand-in devices).

The pictures show what the settings do, drawn from the values; they are not a scope of the audio. FM stacks
are drawn from the category's name ("2-op", "3-op chain", "2 pairs"), and Wave-type shapes are a sketch of the
wave family's harmonics. The organ's tone is a tonewheel sum (each drawbar step about 3 dB) whatever the
model; the vibrato depths, rotary speeds, percussion decays, piano touch curves, timbre curves and compressor
ratios are sketches of what each setting does, not measured from the plugins.

## Plugin variables: `plugin-env`

`/storage/mpc-live-os/plugin-env` (`crates/common/src/plugin_env.rs`): `KEY=VALUE` lines every plugin host
inherits, for plugins that read settings from the environment. `#` starts a comment. A variable already set is
kept; `lived --plugin-env KEY=VALUE` sets one over the file.

## Importers

An importer writes presets in the library's format (`library/sounds/*.json`, `library/steps/*.json`,
`crates/rig/src/library.rs`), with `tags` and `from` saying where they came from. Live OS lists them like any
other preset.

## Planned

- **MIDI device profiles**: `midi-devices/<name>.json` describes an outside instrument (USB name, channels,
  program addressing, CC names) for MIDI out layers and the aux keyboard.
