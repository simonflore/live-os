# Extensions

Status: 2026-12-20. Contract `api = 1`.

Ours: what is personal to one player or a small group (a band's setlist app, an importer for one instrument)
lives outside Live OS. Live OS talks to it through files and a command that answers JSON, never linked code. So
an extension keeps its own licence, a broken one cannot take the sound down, and it can be written in any
language.

This page says what can be extended and the contract for each. The exact fields live in the code that reads
them; each section names that file.

## Extension points

| Point | What it adds | Form | Where |
|---|---|---|---|
| [Setlist source](#setlist-source) | Where the set comes from | command | `extensions/<name>/` |
| [Library source](#library-source) | Sets, groups and songs to pick from | command | `extensions/<name>/` |
| [Devices](#devices) | Plugins that act as devices, and the FX rack | file | `devices.json` |
| [Device panels](#device-panels) | A device's own page on the screen | file + plugin query | `liveos-panel.json` |
| [Plugin variables](#plugin-variables) | Settings plugins read from the environment | file | `plugin-env` |
| [Presets](#presets) | Imported sounds and parts | files | `library/` |

Paths are under `/storage/mpc-live-os` on the MPC.

## Rules for every point

- Live OS keeps working without it. A missing or broken extension means the built-in behaviour, never no sound.
- An extension or file with an `api` this build does not know is skipped.
- Secrets stay in the extension's own folder. Live OS never shows them, so neither should error output.
- Nothing needs a network at a gig: a source may use one, but Live OS keeps the last good set when a call fails.

## Command extensions

A folder `extensions/<name>/` with an `extension.toml`:

```toml
name = "Band app"            # shown on screen
version = "1.0"
api = 1
provides = ["setlist", "library"]
command = "bin/band-app"     # relative to the folder, executable
```

Live OS reads only this file and runs `command`. Extensions are looked at by folder name; the first that
provides what is asked for is used. `$MPC_EXTENSIONS_DIR` points elsewhere for tests.

How the command runs:

- Its working directory is the extension's folder, also in `LIVEOS_EXTENSION_DIR`.
- Exit 0: the answer is JSON on stdout. Anything else is a failure, and the last non-empty stderr line is shown
  as `<name>: <line>`.
- It is stopped after 30 s.

Code: `crates/setlist/src/extension.rs`.

### Setlist source

`command fetch --today YYYY-MM-DD [--wanted W]`

- stdin: the cached set, or nothing. A source may keep it while it is still current (a gig past midnight).
- `--wanted`: an id or name the source understands, or `upcoming:` for the next set. Without it, the source
  chooses.
- stdout: one [set](#the-set).

A hand-written `setlist.txt` or `setlist.json` wins over any source (`crates/setlist/src/file.rs`).

### Library source

`command list setlists|groups|songs --today YYYY-MM-DD`

- stdout: `[{"id": "...", "name": "...", "info": "..."}]` in the order to show them; `info` is one short line.
- Picking an item calls `fetch --wanted <id>`, so an id is whatever `fetch` understands.

### The set

JSON of `setlist::Set`, `format` 1 (`crates/setlist/src/model.rs`). A short example:

```json
{
  "format": 1, "setlist_id": "wedding-20-dec", "name": "Wedding 20 Dec", "date": "2026-12-20",
  "entries": [
    { "kind": "song", "entry_id": "e-1", "song_id": "opening-song", "title": "Opening Song",
      "key": "C#m", "tempo": 128.0, "steps": [ {"step_id": "verse", "name": "Verse"} ],
      "step_sequence": ["verse", "verse"], "chords": "[Verse]\nC#m A E B x2" },
    { "kind": "note", "note_id": "n-1", "text": "Break", "note_kind": "break", "break_seconds": 900 }
  ]
}
```

What matters for a source:

- `song_id` and `step_id` are the keys sounds are saved under: keep them stable when the order changes.
  `entry_id` tells two placements of one song apart.
- `step_sequence` is the playing order; a step can repeat.
- `program` (per step or song) sends a program change to an outside instrument.
- `group` makes a medley (runs through) or a bundle. Breaks and cue cards stop a medley.

#### Chord charts

`chords` is a chords-only chart, lines split by `\n`: `[Section]`, `[×N]` … `[/×]` for a repeated group,
`[[step]]` (skipped), `# comment`, `{column_break}` or `{colb}`, an empty line for a gap, else chords with `xN` repeats
(`crates/ui/src/chords.rs`).

## File extensions

### Devices

`devices.json` says which plugins run as single-layer devices (always loaded; Live OS does the layering) and
which plugin is the FX rack. Without it every plugin is an ordinary instrument. A table that names no rack gets
Live FX, the rack Live OS ships (`plugins/live-fx`, `docs/live-fx.md`), where it is installed; with no rack plugin at
all the built-in reverb and delay are the shared FX.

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

A device runs from its own `folder`, else from `shared` with those variables set. `hidden` folders are never
offered as instruments. Code: `crates/rig/src/devices.rs`.

### Device panels

A device can get its own page instead of the generic plugin page. Two parts:

1. **The plugin answers queries.** `effVendorSpecific` with index `0x53345131` ("S4Q1"), a buffer holding a JSON
   question, and its size. The plugin writes a JSON answer and returns its length (0: it does not answer; at or
   over the size: ask again with a bigger buffer). Questions: `hello`, `params`, `catalog`, `pick`, `osc`. Live
   OS asks only from the control thread. Code: `crates/vst2/src/plugin.rs` (`query`), `crates/rig/src/s4.rs`.
2. **A panel file** says what goes on which tab and what the Q-Links turn there: `panel` in `devices.json`, else
   `liveos-panel.json` in the plugin folder. A panel can be tabs or a signal-flow map. The fields are documented
   in `crates/rig/src/panel.rs`; `crates/rig/panels/` holds working examples, and `crates/rig/src/s4demo.rs` is a
   stand-in plugin that answers every question.

Any plugin can have such a page, not only a device: a plugin folder holding `liveos-panel.json` gets one when the
plugin answers `hello` (2026-12-17). `"look": "os"` in the file draws it in Live OS's own design instead of the
stage instrument's material (signal-flow panels). `plugins/live-piano` is the example: its panel file and its
answers in `src/lib.rs`. `plugins/live-synth` (2026-12-20) shows the rest: a preset list on the first tile
(`catalog` kind `preset`), an `osc` graphic that names its type, category, wave and control fields (choices whose
names follow the type, shown as keys in the section), and envelopes with a `sustain` field. `plugins/live-sampler`
(2026-12-20) adds kits still to get: `catalog` items with `"installed": false` (Live OS adds their size to the
label), a `pick` that starts the download, and `current[""].status` saying how far it is or why it failed. A
`level` graphic takes a `note` when its control is not the output level.

A plain plugin that answers no questions at all (an LV2 in lv2vst, any VST2) can still have one: its panel file
adds `title` and `fields`, which say what each of its parameters is by name (`{"type": "int", "min": 0, "max": 8}`,
`{"type": "choice", "choices": [...]}`, `{"type": "bool"}`), and Live OS reads them from the plugin's parameter
list itself (2026-12-17). It has no lists to pick from. `tools/lv2/setbfree-organ.liveos-panel.json` is the example.

### Sound catalogs

Status 2026-12-20. Get sounds (Live OS) reads JSON catalogs of sample kits for Live Sampler and Live Piano:
the one built in (`plugins/live-kit/catalog/sounds.json`), the site's copy (`/sounds/catalog.json`, its
address set at release time by `LIVEOS_SOUNDS_CATALOG`, so new kits need no release) and one address per
line in `/storage/mpc-live-os/sounds/sources.txt`. The first catalog to name an id keeps it. A kit:
`id`, `name`, `category`, `kind` (`sampler` or `piano`), `tags`, `preview` (one note, M4A/MP3/WAV/FLAC),
`source`, `samples`, `range`, `credit`, `licence` (SPDX), `mb`, and either `sfz` (an address) or `base` with
`files` or `list` (a JSON list of names); `octave_offset`, `auto_loop`, `max_seconds`, `skip`. Kits are
packed to `.lpk` in `/storage/mpc-live-os/sounds/<kind>/`. Ours: only licences that let anyone share
(CC0, CC-BY with credit).

### Plugin variables

`plugin-env`: `KEY=VALUE` lines every plugin host inherits; `#` starts a comment. A variable already set is kept,
and `lived --plugin-env KEY=VALUE` sets one over the file. Code: `crates/common/src/plugin_env.rs`.

### Presets

An importer writes presets in the library's format, `library/sounds/*.json` and `library/steps/*.json`, with
`tags` and `from` saying where they came from. Live OS lists them like any other preset. Code:
`crates/rig/src/library.rs`.

## Planned

- **MIDI device profiles**: `midi-devices/<name>.json` describing an outside instrument (USB name, channels,
  program addressing, CC names) for MIDI out layers and the aux keyboard.
