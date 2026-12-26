// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! live-mcp: an MCP server on stdio that lets Claude read and shape the Live OS (songs, steps,
//! sounds, plugin parameters, FX) through lived's control socket (`rig::control`). Ours (
//! 2026-12-08). It runs on the Mac and reaches the MPC over the SSH login Developer Mode already
//! gives (`livectl --pipe` on the unit), or the Mac simulator's socket with `--sim`.
//!
//! This file is the MCP side: the tools, how each becomes a control question, and the JSON-RPC
//! messages. `main.rs` holds the line to the engine.

use serde_json::{json, Map, Value};

pub const PROTOCOL: &str = "2025-06-18";

/// The line to the engine: one question out, its answer back (both one JSON line).
pub trait Link {
    fn ask(&mut self, q: &Value) -> Result<Value, String>;

    /// `livectl` run once on the MPC with these arguments (setups: docs/setups.md), its output.
    /// Only a line over SSH reaches the unit's drives.
    fn livectl(&mut self, _args: &[String]) -> Result<String, String> {
        Err("Setups are on the MPC's SD card or USB stick: live-mcp reaches them only over SSH, not with --sim or --socket".into())
    }
}

pub const INSTRUCTIONS: &str = "Live OS is a custom live app on an MPC Key 37 G2. A setlist has \
songs; each song has steps (Verse, Chorus...). A step has sounds (layers): a plugin with its preset and parameters, a key \
zone, level, transpose, velocity range and sends to the step's reverb and delay. A step without sounds of its own plays the \
nearest earlier step's. Each step has its own FX (reverb, delay and FX racks, all off on a new step); sounds can also have \
their own FX chain (own_fx). Each chain has 8 units whose type comes from list_fx_types.\n\
Library first: finished sounds go into the preset library (save_preset: a sound, or a whole step), which \
the player loads where they want; live edits on the current step are for trying things out, and the player decides what is kept. \
To build a new sound, use the scratch step: scratch on lends the step playing now empty (nothing on it is ever saved to the song), \
build and save_preset there, then scratch off gives the step back as it was (moving the set does too). The keybed plays the scratch \
step meanwhile, so ask before turning it on while the player may be playing. play_notes answers with meters (peak_db per sound, \
out_peak_db, limiter_db) for setting levels; meters reads them after the player's own playing.\n\
How to work: status first, then get_step for the sounds, list_params with a filter (\"cutoff\", \"attack\", \"reverb\") to \
find parameters, set_params to change them (values are 0..1; the answer shows the plugin's own display such as \"1.2 s\"), \
play_notes to hear the result, undo to take an edit back. Edits apply to the step playing now and are heard at once. status shows \
save_mode: auto writes them two seconds later like a screen edit; manual waits for save; locked (playing live) never saves, \
refuses save and preset writes, and drops a song's edits once the set moves to another song. goto moves the whole MPC to another step (what the \
keybed plays changes), so ask before using it while the player may be playing. set_plugin cannot be undone.\n\
Beyond the sounds: set_arp (arpeggiator, list_arp_patterns), set_scale_lock (wrong keys play scale or chord notes), set_morph (wheel, aftertouch, pedal or Q-Link sweeps), set_perform_knob (what the Perform \
Q-Links turn), set_step (scenes I/II, which step's sounds play), set_song (transpose, timing, swing, gapless), MIDI out layers (add_midi_out, set_midi_out), \
midi_status/set_midi/set_patch (device roles, Follow PC and its program-change table), list_device_sounds/pick_device_sound (a device's pianos and samples), \
set_settings (master EQ, limiter, line in, clock, scenes), add_song (NEW or JAM after the song playing), \
set_parts (sequencer parts from a MIDI file), set_pads (library samples on pads) and setups (list_setups, save_setup, restore_setup: the whole setup on the SD card). play_scene, set_settings and the MIDI table act on the whole MPC: say what you change.";

fn int(desc: &str) -> Value {
    json!({ "type": "integer", "description": desc })
}

fn num(desc: &str) -> Value {
    json!({ "type": "number", "description": desc })
}

fn kind_prop() -> Value {
    json!({ "type": "string", "enum": ["sound", "step"] })
}

fn target_props() -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("layer".into(), int("The sound's place in the current step (0-based, from get_step)."));
    m.insert("own_fx".into(), json!({ "type": "boolean", "description": "Aim at the sound's own FX chain instead of its plugin." }));
    m.insert("rack".into(), int("Aim at the current step's FX rack with this index instead of a sound."));
    m
}

/// Page size when a list tool is not given a limit, and the most one page may hold. Ours: one
/// library page stays well inside Claude's tool-result limit (the whole library was ~290k
/// characters, seen 2026-12-09).
const PAGE: usize = 50;
const PAGE_MAX: usize = 200;

fn page_props(mut v: Vec<(&str, Value)>) -> Map<String, Value> {
    v.push(("offset", int("Skip this many entries (from next_offset of the page before).")));
    v.push(("limit", int("Entries per page, default 50, at most 200.")));
    v.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

/// One page of `list`: the entries from `offset`, at most `limit`, with what is needed to ask for the next.
fn page(list: Vec<Value>, a: &Value) -> (Vec<Value>, Value) {
    let total = list.len();
    let offset = a.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
    let limit = a.get("limit").and_then(Value::as_u64).map(|l| (l as usize).clamp(1, PAGE_MAX)).unwrap_or(PAGE);
    let end = offset.saturating_add(limit).min(total);
    let items: Vec<Value> = list.into_iter().skip(offset).take(limit).collect();
    let next = if end < total { json!(end) } else { Value::Null };
    (items, json!({ "total": total, "offset": offset, "next_offset": next }))
}

/// Shapes an engine answer for Claude: list tools come back a page at a time.
fn shape(name: &str, a: &Value, mut r: Value) -> Value {
    match name {
        "list_library" => {
            let list = r.get_mut("presets").map(Value::take).and_then(|v| if let Value::Array(v) = v { Some(v) } else { None }).unwrap_or_default();
            let (items, info) = page(list, a);
            r["presets"] = items.into();
            merge(&mut r, info);
            r
        }
        "list_presets" => {
            // Seen 2026-12-09: a synth device lists 1739 programs (its 512 slots, then every
            // program file under Content, where imported backups repeat names). Names alone cannot
            // tell a repeat from a newer copy, so all stay; a filter and pages keep it short.
            let f = a.get("filter").and_then(Value::as_str).map(str::to_lowercase);
            let all = r.get_mut("presets").map(Value::take).and_then(|v| if let Value::Array(v) = v { Some(v) } else { None }).unwrap_or_default();
            let list: Vec<Value> = all.into_iter().filter(|e| f.as_ref().is_none_or(|f| e.get(1).and_then(Value::as_str).unwrap_or("").to_lowercase().contains(f))).collect();
            let (items, info) = page(list, a);
            r["presets"] = items.into();
            merge(&mut r, info);
            r
        }
        _ => r,
    }
}

fn merge(r: &mut Value, extra: Value) {
    if let (Value::Object(r), Value::Object(e)) = (r, extra) {
        r.extend(e);
    }
}

fn schema(props: Map<String, Value>, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": props, "required": required, "additionalProperties": false })
}

/// One tool: name, description, input schema, and whether it changes anything.
struct Tool {
    name: &'static str,
    desc: &'static str,
    schema: Value,
    writes: bool,
}

fn tools() -> Vec<Tool> {
    let t = |name, desc, schema, writes| Tool { name, desc, schema, writes };
    let props = |pairs: Vec<(&str, Value)>| pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect::<Map<String, Value>>();
    let with_target = |mut extra: Map<String, Value>| {
        let mut m = target_props();
        m.append(&mut extra);
        m
    };
    let sound_fields = props(vec![
        ("layer", int("The sound's place in the current step (0-based).")),
        ("name", json!({ "type": "string", "description": "What the player calls it: 1 to 24 characters, as on the screen." })),
        ("level_db", num("Level in the mix, dB, -40..12.")),
        ("lo", int("Lowest key, MIDI note (60 = C4).")),
        ("hi", int("Highest key, MIDI note.")),
        ("transpose", int("Semitones, -48..48.")),
        ("mute", json!({ "type": "boolean" })),
        ("vel_lo", int("Lowest velocity it answers to, 1..127 (for velocity switches).")),
        ("vel_hi", int("Highest velocity it answers to, 1..127.")),
        ("curve", json!({ "type": "string", "enum": ["soft", "normal", "hard"], "description": "Velocity curve." })),
        ("channel", int("0: the MPC's own keys; 1..16: an external keyboard's MIDI channel.")),
        ("input", json!({ "type": "string", "description": "The device its channel comes from, by name: \"\" any input, \"MIDI\" MIDI IN, or a USB device's name." })),
        ("aux", json!({ "type": "boolean", "description": "Played by the aux keyboard (the Rig page's Aux device)." })),
        ("aux_keys", json!({ "type": "boolean", "description": "An aux sound played by the MPC keys instead of the aux keyboard (Keys → Aux, per sound)." })),
        ("reverb_send", num("Send to the step's reverb, 0..1.")),
        ("delay_send", num("Send to the step's delay, 0..1.")),
        ("fade", int("Split crossfade, keys.")),
        ("sustain", json!({ "type": "boolean", "description": "Takes the sustain pedal." })),
        ("bend", json!({ "type": "boolean", "description": "Takes pitch bend (0xE0)." })),
        ("modwheel", json!({ "type": "boolean", "description": "Takes the mod wheel (CC 1). Auto-suppressed while this sound has a Wheel morph." })),
        ("aftertouch", json!({ "type": "boolean", "description": "Takes channel and poly aftertouch. Auto-suppressed while this sound has an Aftertouch morph." })),
        ("scene", json!({ "type": "string", "enum": ["both", "i", "ii"], "description": "The scenes it plays on (the step gets a scene II when it has none; scenes must be on)." })),
        ("expression_heel_db", num("Follows the expression pedal, with this level at the heel (dB, -60..-1).")),
        ("no_expression", json!({ "type": "boolean", "description": "Stops following the expression pedal." })),
    ]);
    vec![
        t("status", "Where the set is (song, step), the sounds playing, the engine's load, dropouts, memory and the step's FX.", schema(Map::new(), &[]), false),
        t("list_set", "Every song of the setlist with its steps, which steps have sounds of their own and which play another step's.", schema(Map::new(), &[]), false),
        t(
            "get_step",
            "A step's sounds in full: plugin, preset, keys, level, transpose, velocity, curve, sends, own FX, scene II. Without arguments: the step playing now. Other steps are read from their files (not editable until goto).",
            schema(props(vec![("song", int("Song index (from list_set).")), ("step", int("Step index in the song's sequence."))]), &[]),
            false,
        ),
        t(
            "list_params",
            "A plugin's parameters with their values (0..1) and displays. Use a filter: some plugins have hundreds. Aim with layer, layer + own_fx, or rack.",
            schema(with_target(props(vec![("filter", json!({ "type": "string", "description": "Only names containing this (case ignored)." }))])), &[]),
            false,
        ),
        t(
            "list_presets",
            "A plugin's presets (index, name) and the current one, a page at a time (total and next_offset tell what is left). Some plugins list well over a thousand, so use a filter.",
            schema(with_target(page_props(vec![("filter", json!({ "type": "string", "description": "Only names containing this (case ignored)." }))])), &[]),
            false,
        ),
        t("list_plugins", "The instrument plugins installed, by folder name and short name.", schema(Map::new(), &[]), false),
        t("list_fx_types", "The FX unit types a chain's unit can be (index, name, family).", schema(Map::new(), &[]), false),
        t("goto", "Moves the MPC to a step: what the keybed plays changes. Ask the player first if they may be playing.", schema(props(vec![("song", int("Song index.")), ("step", int("Step index."))]), &["song", "step"]), true),
        t(
            "set_params",
            "Sets parameters of a plugin on the current step (heard at once). Each param by index or by name (exact, or the one name containing it). Values 0..1. One undo takes back the whole call.",
            schema(
                with_target(props(vec![(
                    "params",
                    json!({ "type": "array", "minItems": 1, "items": { "type": "object", "properties": { "param": { "type": ["integer", "string"], "description": "Index or name." }, "value": { "type": "number", "description": "0..1" } }, "required": ["param", "value"] } }),
                )])),
                &["params"],
            ),
            true,
        ),
        t("set_preset", "Loads preset `index` (from list_presets) on a plugin of the current step.", schema(with_target(props(vec![("index", int("Preset index."))])), &["index"]), true),
        t("set_sound", "Changes a sound's settings on the current step; the ones left out stay.", schema(sound_fields, &["layer"]), true),
        t("add_sound", "Adds a sound with this plugin (folder or short name from list_plugins) to the current step, full keyboard.", schema(props(vec![("plugin", json!({ "type": "string" }))]), &["plugin"]), true),
        t("remove_sound", "Removes a sound from the current step. Undo puts it back.", schema(props(vec![("layer", int("The sound's place."))]), &["layer"]), true),
        t("set_plugin", "Puts another plugin on a sound (starting from its default sound). Cannot be undone.", schema(props(vec![("layer", int("The sound's place.")), ("plugin", json!({ "type": "string" }))]), &["layer", "plugin"]), true),
        t("set_own_fx", "Gives a sound its own FX chain (on) or takes it away.", schema(props(vec![("layer", int("The sound's place.")), ("on", json!({ "type": "boolean" }))]), &["layer", "on"]), true),
        t(
            "set_fx_unit",
            "Sets unit `unit` (0..7) of an FX chain (a rack, or a sound's own FX with own_fx) to a type from list_fx_types, by index or name; \"Off\" removes it. Its knobs are then parameters of the chain (list_params with own_fx or rack).",
            schema(with_target(props(vec![("unit", int("Unit 0..7.")), ("type", json!({ "type": ["integer", "string"] }))])), &["unit", "type"]),
            true,
        ),
        t(
            "set_fx",
            "The current step's reverb and delay (each step has its own FX, off on a new step; sounds reach them by their reverb_send and delay_send).",
            schema(
                props(vec![
                    ("reverb_on", json!({ "type": "boolean" })),
                    ("delay_on", json!({ "type": "boolean" })),
                    ("reverb_db", num("Reverb return, dB, -40..6.")),
                    ("reverb_decay", num("0 room .. 1 hall.")),
                    ("delay_db", num("Delay return, dB, -40..6.")),
                    ("delay_note", json!({ "type": "string", "enum": ["1/4", "1/8.", "1/8", "1/2"], "description": "Delay time at the song's tempo." })),
                    ("delay_feedback", num("0..0.9.")),
                ]),
                &[],
            ),
            true,
        ),
        t(
            "play_notes",
            "Plays notes on the current step's sounds, as the keybed would, then lets go, and answers when they have rung out with how loud each sound and the output peaked (meters: peak_db per sound, out_peak_db, limiter_db; dBFS, null for silence). For hearing and levelling an edit.",
            schema(props(vec![("notes", json!({ "type": "array", "items": { "type": "integer" }, "description": "MIDI notes (60 = C4)." })), ("velocity", int("1..127, default 100.")), ("ms", int("How long, default 800, at most 10000.")), ("sustain_ms", int("Hold the sustain pedal down from before the notes for this long (ms, at most 10000), as the player's foot would; leave out for no pedal."))]), &["notes"]),
            true,
        ),
        t(
            "scratch",
            "on: the step playing now is lent empty as a scratch step for building sounds; nothing on it is ever saved to the song (save is refused there), and save_preset keeps what is built. off: the step comes back exactly as it was (moving the set does this too). Edits from before cannot be undone across it. status shows scratch.",
            schema(props(vec![("on", json!({ "type": "boolean" }))]), &["on"]),
            true,
        ),
        t(
            "meters",
            "How loud each sound of the current step, the output and the limiter got since the meters were last reset (peak_db, out_peak_db: dBFS, null for silence; limiter_db: its deepest reduction). reset clears them after answering. play_notes resets and reads them by itself; use this to measure the player's own playing.",
            schema(props(vec![("reset", json!({ "type": "boolean" }))]), &[]),
            false,
        ),
        t(
            "levels",
            "Level match: every song of the set with what was measured of it while it played (seconds, loudness in LUFS before its level, heard with the level playing now, peak_db, spread_db between its steps), its saved level_db, a proposed_db waiting to be saved, a note on what to look at, and target (the set's middle, LUFS). One level per song; the line in is not measured.",
            schema(props(vec![]), &[]),
            false,
        ),
        t(
            "level_match",
            "Level match: action match proposes a level per measured song toward the set's middle (they play at once), save keeps the proposals, revert drops them, nudge moves song_id's level by db (a proposal), forget drops what was measured of song_id. Answers with the levels.",
            schema(props(vec![("action", json!({ "type": "string", "enum": ["match", "save", "revert", "nudge", "forget"] })), ("song_id", json!({ "type": "string" })), ("db", num("For nudge: dB to move the song's level by."))]), &["action"]),
            true,
        ),
        t(
            "list_library",
            "The preset library: sound presets (one sound: plugin and its whole sound, keys, level, sends, own FX) and step presets (all of a step's sounds). Filter matches names, notes and tags. It holds hundreds of presets, so it comes a page at a time (total and next_offset tell what is left); a filter is the quicker way in.",
            schema(page_props(vec![("kind", kind_prop()), ("filter", json!({ "type": "string" }))]), &[]),
            false,
        ),
        t("get_preset", "One preset in full: each sound's settings and a summary of its plugin state.", schema(props(vec![("kind", kind_prop()), ("name", json!({ "type": "string" }))]), &["kind", "name"]), false),
        t(
            "save_preset",
            "Saves the current step's sound `layer` as a sound preset, or the step as a step preset (all its sounds, or only those in `layers`), with the plugins' sounds as they are now. Existing names need replace (the old one goes to the library's trash). This is where finished sound design goes; build new sounds on the scratch step (scratch) so no song is touched.",
            schema(
                props(vec![
                    ("kind", kind_prop()),
                    ("name", json!({ "type": "string" })),
                    ("layer", int("The sound to save (sound presets).")),
                    ("layers", json!({ "type": "array", "items": { "type": "integer" }, "description": "Step presets: only these sounds (places on the step), not all of them." })),
                    ("notes", json!({ "type": "string", "description": "What it is for, how it was made." })),
                    ("tags", json!({ "type": "array", "items": { "type": "string" } })),
                    ("replace", json!({ "type": "boolean" })),
                ]),
                &["kind", "name"],
            ),
            true,
        ),
        t(
            "update_preset",
            "Writes the preset the current step's sound `layer` (kind sound) or the whole step (kind step) came from over with how it sounds now: its name, notes and tags stay. An imported preset keeps its import in the library's originals. Use save_preset for a new one.",
            schema(props(vec![("kind", kind_prop()), ("layer", int("The sound to update (sound presets)."))]), &["kind"]),
            true,
        ),
        t(
            "edit_preset",
            "Changes a preset in the library without loading it: new name, notes, tags, or the settings of one of its sounds (level, keys, sends...; same fields as set_sound). Plugin sounds are shaped live and saved with save_preset.",
            schema(
                props(vec![
                    ("kind", kind_prop()),
                    ("name", json!({ "type": "string" })),
                    ("new_name", json!({ "type": "string" })),
                    ("notes", json!({ "type": "string" })),
                    ("tags", json!({ "type": "array", "items": { "type": "string" } })),
                    ("layer", int("Which sound of the preset (0 for a sound preset).")),
                    ("settings", json!({ "type": "object", "description": "Fields as set_sound takes them, without layer." })),
                ]),
                &["kind", "name"],
            ),
            true,
        ),
        t("load_preset", "Puts a preset on the current step: a sound preset is added as a new sound, a step preset replaces the step's sounds. Undo takes it back.", schema(props(vec![("kind", kind_prop()), ("name", json!({ "type": "string" }))]), &["kind", "name"]), true),
        t("delete_preset", "Moves a preset to the library's trash.", schema(props(vec![("kind", kind_prop()), ("name", json!({ "type": "string" }))]), &["kind", "name"]), true),
        t("list_arp_patterns", "The arp patterns to start from (name, what it is for), for set_arp's pattern.", schema(Map::new(), &[]), false),
        t(
            "set_arp",
            "A sound's arpeggiator on the current step (heard at once, saved with the step; get_step shows each sound's arp). Gives the sound an arp when it has none. \
pattern: a name from list_arp_patterns (sets the lane and the settings that go with it). settings: only the fields to change, applied after the pattern: \
on (bool), mode (up, down, up_down, as_played, random, chord, thumb), rate (quarter, eighth_d, quarter_t, eighth, sixteenth_d, eighth_t, sixteenth, sixteenth_t, thirty_second), \
gate 0.05..1, octaves 1..4, octave_dir (up, down, up_down), swing -25..25 (on top of the song's), fill 0..1 (0.5 plays the lane as written), velocity (\"as_played\" or {\"fixed\": 1..127}), \
accent_amount, latch, pedal_latches, restart (never, new_chord, bar), lane (1..32 steps, the whole lane: each {kind: play|rest|tie, accent -1..1, octave -2..2, pick: \"auto\"|\"chord\"|{\"held\": n}, long, ratchet 1..4}). \
remove takes the arp away. One undo takes back the whole call.",
            schema(
                props(vec![
                    ("layer", int("The sound's place in the current step.")),
                    ("pattern", json!({ "type": "string" })),
                    ("settings", json!({ "type": "object", "description": "Arp fields to change." })),
                    ("remove", json!({ "type": "boolean" })),
                ]),
                &["layer"],
            ),
            true,
        ),
        t(
            "set_scale_lock",
            "A sound's scale lock on the current step (heard at once, saved with the step; get_step shows scale_lock and lock_plays): keys outside the scale play the nearest scale note \
before the sound hears them, so nothing wrong sounds; the split goes by the key pressed. Gives the sound a lock when it has none. settings: only the fields to change: \
mode (scale; chord: only the notes of the chord held on other sounds; chord_scale: chord notes plus scale notes between), key_from (song: the setlist key, else the key heard; \
detected: the key heard (set_settings chord_detect); fixed: tonic 0..11 (0 = C) and minor), scale (key: the key's own major or natural minor; major, minor, dorian, mixolydian, \
harmonic_minor, penta_major, penta_minor, blues), wrong (nearest, up, mute), white_keys (the white keys play the scale from C = tonic, black keys nothing). remove takes it off.",
            schema(
                props(vec![
                    ("layer", int("The sound's place in the current step.")),
                    ("settings", json!({ "type": "object", "description": "Scale lock fields to change." })),
                    ("remove", json!({ "type": "boolean" })),
                ]),
                &["layer"],
            ),
            true,
        ),
        t(
            "set_morph",
            "A morph: a source sweeps a parameter between two values (0..1), as on a stage keyboard. source: wheel, aftertouch, pedal (expression), q1..q4 (a Perform Q-Link with no parameter of its own), \
or cc<port>.<controller> for a USB controller's knob (port from midi_status). from: the value with the source at rest (left out: the parameter's value now, or the morph's start when it exists); \
to: with the source at full. Several sources on one parameter add up. Aim with layer, layer + own_fx, or rack, like set_params. get_step lists each sound's morphs.",
            schema(
                with_target(props(vec![
                    ("source", json!({ "type": "string" })),
                    ("param", json!({ "type": ["integer", "string"], "description": "Index or name." })),
                    ("from", num("0..1.")),
                    ("to", num("0..1.")),
                ])),
                &["source", "param", "to"],
            ),
            true,
        ),
        t(
            "remove_morph",
            "Takes a morph away; its parameter stays where the source at rest left it.",
            schema(with_target(props(vec![("source", json!({ "type": "string" })), ("param", json!({ "type": ["integer", "string"] }))])), &["source", "param"]),
            true,
        ),
        t(
            "set_step",
            "The current step's structure. scene_ii true gives the step a scene II (a copy of scene I; then set_sound scene says which sounds play on which), false takes it away. \
play_scene 1 or 2 switches scenes as the scene pedal does (what is heard changes; not saved). own true gives the step its own copy of the sounds it borrows; \
own false makes it play the nearest earlier step's sounds again and drops its own; same_as plays another step's sounds (index in the song's steps). tempo: song (the song's tempo), follow (the drummer's, all the step long) \
or catch (listens until it locks, then holds it); later steps inherit it; get_step shows it, status shows follow and tempo_followed. Scenes need set_settings scenes on. Not undoable: set it back with this tool.",
            schema(
                props(vec![
                    ("scene_ii", json!({ "type": "boolean" })),
                    ("play_scene", int("1 or 2.")),
                    ("own", json!({ "type": "boolean" })),
                    ("same_as", int("A step index of the current song.")),
                    ("tempo", json!({ "type": "string", "enum": ["song", "follow", "catch"] })),
                ]),
                &[],
            ),
            true,
        ),
        t(
            "set_song",
            "The current song's transpose (-12..12 semitones, every sound), timing (free: arps start on the keys; grid: they follow the bar), swing (50 straight .. 75) and gapless (true, the default: notes held over a song change ring on with the old sound, a device sound (piano, organ, synth) on a second instance; false: the song shares the device instances with its neighbours and a change to or from it ends the held notes).",
            schema(props(vec![("transpose", int("Semitones.")), ("timing", json!({ "type": "string", "enum": ["free", "grid"] })), ("swing", num("50..75.")), ("gapless", json!({ "type": "boolean", "description": "Held notes ring on over a song change." }))]), &[]),
            true,
        ),
        t(
            "set_perform_knob",
            "Puts parameter `param` of sound `layer` on Perform Q-Link `knob` (1-4), shown as `name` (its parameter name when left out); keep carries its value over to the song's next step. \
Without layer and param: frees the Q-Link (or, with only keep or name, changes those). get_step shows perform_knobs.",
            schema(
                props(vec![
                    ("knob", int("1..4.")),
                    ("layer", int("The sound's place.")),
                    ("param", json!({ "type": ["integer", "string"], "description": "Index or name." })),
                    ("name", json!({ "type": "string" })),
                    ("keep", json!({ "type": "boolean" })),
                ]),
                &["knob"],
            ),
            true,
        ),
        t("add_midi_out", "Adds a MIDI out layer to the current step: its keys go to an instrument on a MIDI device (the first instrument plugged in, else MIDI OUT, channel 1). Shape it with set_midi_out.", schema(Map::new(), &[]), true),
        t(
            "set_midi_out",
            "A MIDI out layer's settings, only the fields to change: device (name from midi_status, \"MIDI\" is MIDI OUT), channel 1..16, program 0..127 as sent (instruments show one more; null: none), \
msb, lsb (bank select, 0..127 or null), volume (its level goes out as controller 7), pass ({notes, sustain, bend, modwheel, aftertouch, expression, other_cc}: what it lets through), \
send (more messages on its step: [[status, number, value], ...], e.g. [[176, 74, 64]] is CC 74 = 64 on channel 1). Zone, transpose and level are set_sound's.",
            schema(props(vec![("layer", int("The MIDI out layer's place.")), ("settings", json!({ "type": "object" }))]), &["layer", "settings"]),
            true,
        ),
        t("midi_status", "MIDI devices with their roles and last message, the aux keyboard, Follow PC and the program-change table (rows: program and bank → song and step).", schema(Map::new(), &[]), false),
        t(
            "set_midi",
            "follow_pc: program changes coming in move the set (the program-change table). role: {device, role, on} turns a device's role on or off \
(keys: plays what the MPC keys play; aux: the aux keyboard, one device; pedals; controller: its knobs move morphs; sound: an instrument for MIDI out layers; clock: gets the clock). \
keybed_aux: the MPC's own keys play the aux sounds (as the aux keyboard would) instead of the main ones; alone this is saved, with a KEYS keyboard plugged in they go to aux by themselves.",
            schema(
                props(vec![
                    ("follow_pc", json!({ "type": "boolean" })),
                    ("keybed_aux", json!({ "type": "boolean" })),
                    ("role", json!({ "type": "object", "properties": { "device": { "type": "string" }, "role": { "type": "string", "enum": ["keys", "aux", "pedals", "controller", "sound", "clock"] }, "on": { "type": "boolean" } }, "required": ["device", "role", "on"] })),
                ]),
                &[],
            ),
            true,
        ),
        t(
            "set_patch",
            "A row of the program-change table (used while Follow PC is on): program 1..128 (with msb/lsb bank when set, from device and channel when set; any otherwise) moves the set to song `song` step `step`. \
A step that has a row gets it changed. Any controller or setlist app can then call up that step.",
            schema(
                props(vec![
                    ("song", int("Song index.")),
                    ("step", int("Step index.")),
                    ("program", int("1..128.")),
                    ("msb", int("0..127.")),
                    ("lsb", int("0..127.")),
                    ("channel", int("1..16; 0 or left out: any.")),
                    ("device", json!({ "type": "string", "description": "Left out: any device." })),
                ]),
                &["song", "step", "program"],
            ),
            true,
        ),
        t("remove_patch", "Takes row `row` (from midi_status) out of the program-change table.", schema(props(vec![("row", int("Row index."))]), &["row"]), true),
        t(
            "list_device_sounds",
            "What a device sound (Piano, or Synth playing samples) can play: its categories and what plays now; with category, that category's pianos or samples (id, name, size, installed). Use pick_device_sound with an id as item.",
            schema(props(vec![("layer", int("The sound's place.")), ("category", json!({ "type": "string" }))]), &["layer"]),
            false,
        ),
        t("pick_device_sound", "A device sound plays piano or sample `item` (an id from list_device_sounds); one not installed is fetched first (it may take a while; status shows it).", schema(props(vec![("layer", int("The sound's place.")), ("item", json!({ "type": "string", "description": "The id list_device_sounds gives." }))]), &["layer", "item"]), true),
        t(
            "set_settings",
            "Global settings (status shows them): master EQ (eq_low_db, eq_mid_db, eq_high_db), limiter, boost_db (output boost before the EQ and limiter: 0, 6 or 12 dB), line_db (the line in, -40..12), clock_out (MIDI clock to MIDI OUT), scenes (scene I and II per step in use), chord_detect (the chord held and the key heard, from the notes played: status shows heard_key and chord), \
tempo_source (where a step that follows the tempo listens: line, line_left, line_right or midi_clock).",
            schema(
                props(vec![
                    ("eq_low_db", num("dB.")),
                    ("eq_mid_db", num("dB.")),
                    ("eq_high_db", num("dB.")),
                    ("hpf_hz", int("Master high-pass filter before EQ and limiter, Hz: 0 (off), 40, 60, 80, 100 or 120.")),
                    ("mono", json!({ "type": "string", "enum": ["off", "sum", "left"], "description": "Master mono mode before the limiter: off (stereo), sum (L+R) or left (L to both, avoids stereo piano phase cancellation)." })),
                    ("limiter", json!({ "type": "boolean" })),
                    ("boost_db", num("Output boost before the master EQ and limiter, dB: 0, 6 or 12.")),
                    ("line_db", num("dB, -40..12.")),
                    ("clock_out", json!({ "type": "boolean" })),
                    ("scenes", json!({ "type": "boolean" })),
                    ("chord_detect", json!({ "type": "boolean", "description": "Chord and key detection from the notes played." })),
                    ("tempo_source", json!({ "type": "string", "enum": ["line", "line_left", "line_right", "midi_clock"] })),
                ]),
                &[],
            ),
            true,
        ),
        t(
            "add_song",
            "Adds a song right after the song playing, as NEW (with a title) or JAM (without one) on the MPC: a blank song that starts with the sounds playing now, \
kept across setlist syncs. The set does not move: goto goes there (ask first while the player may be playing). Cannot be undone here; the player removes it on the MPC.",
            schema(props(vec![("title", json!({ "type": "string", "description": "1 to 60 characters; leave out for a Jam." }))]), &[]),
            true,
        ),
        t("list_part_files", "MIDI files that can become the current song's sequencer parts (USB stick, SD card, the midi folder), for set_parts' import.", schema(Map::new(), &[]), false),
        t(
            "set_parts",
            "The current song's sequencer parts (docs/sequencer.md; they play only with the sequencer on, see status): import a file from list_part_files (replaces the song's parts; \
its markers become sections for the steps of the same name), clear them, or set one part's target (the step's sound it plays into, by place) and/or launch \
(now, beat, bar, two_bars). Saved with the song; undo takes it back.",
            schema(
                props(vec![
                    ("import", int("Index from list_part_files.")),
                    ("clear", json!({ "type": "boolean" })),
                    ("part", int("The part to change (0-based, list_set's parts).")),
                    ("target", int("The sound on the current step the part plays into (0-based).")),
                    ("launch", json!({ "type": "string", "enum": ["now", "beat", "bar", "two_bars"] })),
                ]),
                &[],
            ),
            true,
        ),
        t("list_samples", "The samples in the library (id, name, slices, length) and the pads playing now on this step.", schema(Map::new(), &[]), false),
        t(
            "set_pads",
            "Sample pads, for the whole song (song true) or the step playing now (its own pads override the song's): a library sample (id or name from list_samples) on pads \
from pad (0..63, A1 is 0, B1 is 16): as its slices one per pad (default), or as one pad (\"one\") or a loop (\"loop\"); clear takes pads off first. Heard at once, \
saved with the song; undo takes it back.",
            schema(
                props(vec![
                    ("sample", json!({ "type": "string" })),
                    ("pad", int("The first pad, 0..63.")),
                    ("as", json!({ "type": "string", "enum": ["slices", "one", "loop"] })),
                    ("song", json!({ "type": "boolean", "description": "true: the song's pads; false (default): this step's own." })),
                    ("clear", json!({ "type": "array", "items": { "type": "integer" }, "description": "Pads to take off, 0..63." })),
                ]),
                &[],
            ),
            true,
        ),
        t("list_setups", "The setups (whole Live OS setups) on the MPC's SD card or USB stick, and the backups a restore keeps. Over SSH only.", schema(Map::new(), &[]), false),
        t(
            "save_setup",
            "Saves the whole setup (settings, songs' sounds, presets, set, samples) to the SD card (else a USB stick) as Settings > SETUPS does, while Live OS plays on. \
What is saved goes in: in Manual saving, unsaved edits do not. Over SSH only.",
            schema(
                props(vec![
                    ("name", json!({ "type": "string", "description": "1 to 60 characters; a setup of the same name is replaced." })),
                    ("samples", json!({ "type": "boolean", "description": "false leaves the samples out (default true)." })),
                ]),
                &["name"],
            ),
            true,
        ),
        t(
            "restore_setup",
            "Restores a setup from list_setups: it replaces this unit's settings, sounds, presets and set (the current ones are kept as a backup), and Live OS restarts for it, \
so the sound stops for a few seconds. Only after the player said yes: pass confirm true. Over SSH only.",
            schema(
                props(vec![
                    ("folder", json!({ "type": "string", "description": "The setup's folder as list_setups prints it." })),
                    ("confirm", json!({ "type": "boolean" })),
                ]),
                &["folder", "confirm"],
            ),
            true,
        ),
        t("save", "Writes the current song's sounds now (edits are also written two seconds after the last one).", schema(Map::new(), &[]), true),
        t("undo", "Takes back the last edit made through these tools (on the step it was made on).", schema(Map::new(), &[]), true),
    ]
}

/// The tool list for `tools/list` (without the editing tools when read-only).
pub fn tool_list(read_only: bool) -> Value {
    let list: Vec<Value> = tools()
        .into_iter()
        .filter(|t| !read_only || !t.writes)
        .map(|t| {
            json!({
                "name": t.name,
                "description": t.desc,
                "inputSchema": t.schema,
                "annotations": { "readOnlyHint": !t.writes, "destructiveHint": matches!(t.name, "remove_sound" | "set_plugin" | "set_step" | "restore_setup"), "openWorldHint": false },
            })
        })
        .collect();
    json!({ "tools": list })
}

fn target_of(a: &Map<String, Value>) -> Result<Value, String> {
    // A rack or own_fx of the wrong type is refused: read as left out, the edit would land on
    // the sound's plugin instead. A null is an argument left out.
    if let Some(r) = a.get("rack").filter(|v| !v.is_null()) {
        let r = r.as_u64().ok_or("rack is a whole number, 0 or more")?;
        return Ok(json!({ "kind": "rack", "rack": r }));
    }
    let layer = a.get("layer").and_then(Value::as_u64).ok_or("Say which sound (layer) or rack")?;
    let own = match a.get("own_fx").filter(|v| !v.is_null()) {
        None => false,
        Some(v) => v.as_bool().ok_or("own_fx is true or false")?,
    };
    Ok(json!({ "kind": if own { "insert" } else { "sound" }, "layer": layer }))
}

/// A question that only reads, so it can be asked again on a new line when the old one broke
/// (the MPC restarted lived, or the SSH login dropped) without anything happening twice.
pub fn retry_safe(q: &Value) -> bool {
    // A meters reset clears them: asked twice, the second answer has lost the first's peaks.
    let reset = q.get("reset").and_then(Value::as_bool).unwrap_or(false);
    q.get("ask").and_then(Value::as_str).is_some_and(|a| matches!(a, "status" | "set" | "step" | "params" | "presets" | "plugins" | "fx_types" | "library" | "preset" | "arp_patterns" | "midi" | "device_sounds" | "part_files" | "sample_list" | "levels") || (a == "meters" && !reset))
}

/// The control question a tool call becomes.
pub fn question(name: &str, args: &Value, read_only: bool) -> Result<Value, String> {
    let empty = Map::new();
    let a = args.as_object().unwrap_or(&empty);
    let tool = tools().into_iter().find(|t| t.name == name).ok_or_else(|| format!("No tool {name}"))?;
    if read_only && tool.writes {
        return Err("live-mcp runs read-only (--read-only): no edits".into());
    }
    // A misspelt argument would otherwise be dropped and the call carried out without it.
    let known = tool.schema["properties"].as_object().cloned().unwrap_or_default();
    let unknown: Vec<&str> = a.keys().map(String::as_str).filter(|k| !known.contains_key(*k)).collect();
    if !unknown.is_empty() {
        let takes: Vec<&str> = known.keys().map(String::as_str).collect();
        return Err(format!(
            "{name} has no argument {}: nothing was done. It takes {}",
            unknown.iter().map(|k| format!("'{k}'")).collect::<Vec<_>>().join(", "),
            if takes.is_empty() { "none".to_string() } else { takes.join(", ") }
        ));
    }
    let pass = |ask: &str, keys: &[&str]| {
        let mut q = Map::new();
        q.insert("ask".into(), ask.into());
        for k in keys {
            if let Some(v) = a.get(*k) {
                q.insert(k.to_string(), v.clone());
            }
        }
        Value::Object(q)
    };
    Ok(match name {
        "status" => json!({ "ask": "status" }),
        "list_set" => json!({ "ask": "set" }),
        "get_step" => pass("step", &["song", "step"]),
        "list_params" => {
            let mut q = pass("params", &["filter"]);
            q["target"] = target_of(a)?;
            q
        }
        "list_presets" => json!({ "ask": "presets", "target": target_of(a)? }),
        "list_plugins" => json!({ "ask": "plugins" }),
        "list_fx_types" => json!({ "ask": "fx_types" }),
        "goto" => pass("goto", &["song", "step"]),
        "set_params" => json!({ "ask": "set_params", "target": target_of(a)?, "params": a.get("params").cloned().unwrap_or(json!([])) }),
        "set_preset" => json!({ "ask": "set_preset", "target": target_of(a)?, "index": a.get("index").cloned().unwrap_or(Value::Null) }),
        "set_sound" => pass("set_sound", &["layer", "name", "level_db", "lo", "hi", "transpose", "mute", "vel_lo", "vel_hi", "curve", "channel", "input", "aux", "aux_keys", "reverb_send", "delay_send", "fade", "sustain", "bend", "modwheel", "aftertouch", "scene", "expression_heel_db", "no_expression"]),
        "add_sound" => pass("add_sound", &["plugin"]),
        "remove_sound" => pass("remove_sound", &["layer"]),
        "set_plugin" => pass("set_plugin", &["layer", "plugin"]),
        "set_own_fx" => pass("insert", &["layer", "on"]),
        "set_fx_unit" => json!({ "ask": "set_fx_unit", "target": target_of(a)?, "unit": a.get("unit").cloned().unwrap_or(Value::Null), "kind": a.get("type").cloned().unwrap_or(Value::Null) }),
        "set_fx" => pass("set_fx", &["reverb_on", "delay_on", "reverb_db", "reverb_decay", "delay_db", "delay_note", "delay_feedback"]),
        "play_notes" => pass("play", &["notes", "velocity", "ms", "sustain_ms"]),
        "meters" => pass("meters", &["reset"]),
        "levels" => json!({ "ask": "levels" }),
        "level_match" => pass("level_match", &["action", "song_id", "db"]),
        "scratch" => pass("scratch", &["on"]),
        "list_library" => pass("library", &["kind", "filter"]),
        "get_preset" => pass("preset", &["kind", "name"]),
        "save_preset" => pass("save_preset", &["kind", "name", "layer", "layers", "notes", "tags", "replace"]),
        "update_preset" => pass("update_preset", &["kind", "layer"]),
        "edit_preset" => pass("edit_preset", &["kind", "name", "new_name", "notes", "tags", "layer", "settings"]),
        "load_preset" => pass("load_preset", &["kind", "name"]),
        "delete_preset" => pass("delete_preset", &["kind", "name"]),
        "list_arp_patterns" => json!({ "ask": "arp_patterns" }),
        "set_arp" => pass("set_arp", &["layer", "pattern", "settings", "remove"]),
        "set_scale_lock" => pass("set_scale_lock", &["layer", "settings", "remove"]),
        "set_morph" => {
            let mut q = pass("set_morph", &["source", "param", "from", "to"]);
            q["target"] = target_of(a)?;
            q
        }
        "remove_morph" => {
            let mut q = pass("remove_morph", &["source", "param"]);
            q["target"] = target_of(a)?;
            q
        }
        "set_step" => pass("set_step", &["scene_ii", "play_scene", "own", "same_as", "tempo"]),
        "set_song" => pass("set_song", &["transpose", "timing", "swing", "gapless"]),
        "set_perform_knob" => pass("set_perform_knob", &["knob", "layer", "param", "name", "keep"]),
        "add_midi_out" => json!({ "ask": "add_midi_out" }),
        "set_midi_out" => pass("set_midi_out", &["layer", "settings"]),
        "midi_status" => json!({ "ask": "midi" }),
        "set_midi" => pass("set_midi", &["follow_pc", "keybed_aux", "role"]),
        "set_patch" => pass("set_patch", &["song", "step", "program", "msb", "lsb", "channel", "device"]),
        "remove_patch" => pass("remove_patch", &["row"]),
        "list_device_sounds" => pass("device_sounds", &["layer", "category"]),
        "pick_device_sound" => pass("pick_device_sound", &["layer", "item"]),
        "set_settings" => pass("set_settings", &["eq_low_db", "eq_mid_db", "eq_high_db", "hpf_hz", "mono", "limiter", "boost_db", "line_db", "clock_out", "scenes", "chord_detect", "tempo_source"]),
        "add_song" => pass("add_song", &["title"]),
        "list_part_files" => json!({ "ask": "part_files" }),
        "set_parts" => pass("set_parts", &["import", "clear", "part", "target", "launch"]),
        "list_samples" => json!({ "ask": "sample_list" }),
        "set_pads" => pass("set_pads", &["sample", "pad", "as", "song", "clear"]),
        "list_setups" => json!({ "livectl": ["--setup-list"] }),
        "save_setup" => {
            let name = a.get("name").and_then(Value::as_str).map(str::trim).unwrap_or("");
            if name.is_empty() || name.chars().count() > 60 || name.starts_with('-') {
                return Err("A setup name is 1 to 60 characters and does not start with -".into());
            }
            let mut args = vec!["--setup-export".to_string(), "--name".into(), name.into()];
            if a.get("samples").and_then(Value::as_bool) == Some(false) {
                args.push("--no-samples".into());
            }
            json!({ "livectl": args })
        }
        "restore_setup" => {
            if a.get("confirm").and_then(Value::as_bool) != Some(true) {
                return Err("restore_setup replaces the whole setup and restarts Live OS: ask the player, then pass confirm true".into());
            }
            let folder = a.get("folder").and_then(Value::as_str).unwrap_or("");
            if !folder.starts_with('/') || folder.contains("..") {
                return Err("folder is a setup's full path as list_setups prints it".into());
            }
            json!({ "livectl": ["--setup-restore", folder, "--yes"] })
        }
        "save" => json!({ "ask": "save" }),
        "undo" => json!({ "ask": "undo" }),
        _ => return Err(format!("No tool {name}")),
    })
}

/// The MCP server: one JSON-RPC message in, at most one out.
/// How long play_notes waits after letting go before it reads the meters: the release and the
/// reverb's first tail. Ours (2026-12-12).
pub const PLAY_TAIL_MS: u64 = 600;

pub struct Server<L: Link> {
    pub link: L,
    pub read_only: bool,
    next_id: u64,
    /// Waits while play_notes' notes sound (a test replaces it).
    pub pause: Box<dyn FnMut(std::time::Duration)>,
}

impl<L: Link> Server<L> {
    pub fn new(link: L, read_only: bool) -> Server<L> {
        Server { link, read_only, next_id: 1, pause: Box::new(std::thread::sleep) }
    }

    pub fn handle(&mut self, msg: &Value) -> Option<Value> {
        let id = msg.get("id").cloned();
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        let result = match method {
            "initialize" => Ok(json!({
                "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "live-os", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(tool_list(self.read_only)),
            "tools/call" => Ok(self.call(params.get("name").and_then(Value::as_str).unwrap_or(""), params.get("arguments").unwrap_or(&Value::Null))),
            m if m.starts_with("notifications/") => return None,
            _ => Err(json!({ "code": -32601, "message": format!("Unknown method {method}") })),
        };
        let id = id?; // a notification gets no answer
        Some(match result {
            Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
            Err(e) => json!({ "jsonrpc": "2.0", "id": id, "error": e }),
        })
    }

    /// One question to the engine: its result, or why not.
    fn ask(&mut self, mut q: Value) -> Result<Value, String> {
        q["id"] = self.next_id.into();
        self.next_id += 1;
        match self.link.ask(&q) {
            Err(e) => Err(format!("Live OS not reachable: {e}")),
            Ok(reply) if reply.get("ok") == Some(&Value::Bool(true)) => Ok(reply.get("result").cloned().unwrap_or(Value::Null)),
            Ok(reply) => Err(reply.get("error").and_then(Value::as_str).unwrap_or("the engine refused").to_string()),
        }
    }

    fn call(&mut self, name: &str, args: &Value) -> Value {
        let text = |t: String, error: bool| json!({ "content": [{ "type": "text", "text": t }], "isError": error });
        let q = match question(name, args, self.read_only) {
            Ok(q) => q,
            Err(e) => return text(e, true),
        };
        if let Some(cmd) = q.get("livectl").and_then(Value::as_array) {
            let args: Vec<String> = cmd.iter().filter_map(|v| v.as_str().map(String::from)).collect();
            return match self.link.livectl(&args) {
                Ok(out) => text(if out.trim().is_empty() { "Nothing found.".into() } else { out }, false),
                Err(e) => text(e, true),
            };
        }
        if name == "play_notes" {
            // Meters cleared, notes played and rung out, meters read (an older lived without
            // meters still plays: the answer then just has none).
            let _ = self.ask(json!({ "ask": "meters", "reset": true }));
            let mut r = match self.ask(q) {
                Ok(r) => r,
                Err(e) => return text(e, true),
            };
            let ms = args.get("ms").and_then(Value::as_u64).unwrap_or(800).max(args.get("sustain_ms").and_then(Value::as_u64).unwrap_or(0)).min(10_000);
            (self.pause)(std::time::Duration::from_millis(ms + PLAY_TAIL_MS));
            if let Ok(m) = self.ask(json!({ "ask": "meters", "reset": false })) {
                if !r.is_object() {
                    r = json!({ "played": r });
                }
                r["meters"] = m;
            }
            return text(r.to_string(), false);
        }
        match self.ask(q) {
            Ok(r) => text(shape(name, args, r).to_string(), false),
            Err(e) => text(e, true),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers every question with the question itself, so a test sees what was sent.
    struct Echo(Vec<Value>);

    impl Link for Echo {
        fn ask(&mut self, q: &Value) -> Result<Value, String> {
            self.0.push(q.clone());
            if q["ask"] == "undo" {
                return Ok(json!({ "id": q["id"], "ok": false, "error": "Nothing to undo" }));
            }
            Ok(json!({ "id": q["id"], "ok": true, "result": q }))
        }
    }

    fn call<L: Link>(s: &mut Server<L>, name: &str, args: Value) -> Value {
        s.handle(&json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": { "name": name, "arguments": args } })).unwrap()["result"].clone()
    }

    #[test]
    fn a_huge_offset_gives_an_empty_page_not_a_crash() {
        let (items, info) = page(vec![json!(1), json!(2)], &json!({ "offset": u64::MAX }));
        assert!(items.is_empty());
        assert_eq!(info["total"], 2);
        assert_eq!(info["next_offset"], Value::Null);
    }

    #[test]
    fn remove_sound_is_not_said_to_be_final_when_undo_puts_it_back() {
        let list = tool_list(false);
        let t = list["tools"].as_array().unwrap().iter().find(|t| t["name"] == "remove_sound").unwrap();
        assert!(!t["description"].as_str().unwrap().contains("Cannot be undone"), "{}", t["description"]);
        assert!(!INSTRUCTIONS.contains("remove_sound and set_plugin cannot be undone"));
        assert!(INSTRUCTIONS.contains("set_plugin cannot be undone"));
    }

    #[test]
    fn initialize_and_list_tools() {
        let mut s = Server::new(Echo(vec![]), false);
        let r = s.handle(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-03-26" } })).unwrap();
        assert_eq!(r["result"]["protocolVersion"], "2025-03-26");
        assert!(s.handle(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).is_none());
        let all = s.handle(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })).unwrap();
        let names: Vec<&str> = all["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert!(names.contains(&"set_params") && names.contains(&"status"));
        s.read_only = true;
        let ro = s.handle(&json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" })).unwrap();
        assert!(ro["result"]["tools"].as_array().unwrap().iter().all(|t| t["annotations"]["readOnlyHint"] == true));
        let e = s.handle(&json!({ "jsonrpc": "2.0", "id": 4, "method": "nope" })).unwrap();
        assert_eq!(e["error"]["code"], -32601);
    }

    #[test]
    fn tools_become_control_questions() {
        let mut s = Server::new(Echo(vec![]), false);
        call(&mut s, "set_params", json!({ "layer": 1, "own_fx": true, "params": [{ "param": "Mix", "value": 0.3 }] }));
        assert_eq!(s.link.0[0]["target"], json!({ "kind": "insert", "layer": 1 }));
        assert_eq!(s.link.0[0]["params"][0]["param"], "Mix");
        call(&mut s, "list_params", json!({ "rack": 0, "filter": "decay" }));
        assert_eq!(s.link.0[1], json!({ "ask": "params", "filter": "decay", "target": { "kind": "rack", "rack": 0 }, "id": 2 }));
        call(&mut s, "set_fx_unit", json!({ "rack": 1, "unit": 2, "type": "Hall" }));
        assert_eq!(s.link.0[2]["kind"], "Hall");
        call(&mut s, "set_sound", json!({ "layer": 0, "level_db": -4 }));
        assert_eq!(s.link.0[3], json!({ "ask": "set_sound", "layer": 0, "level_db": -4, "id": 4 }));
        call(&mut s, "scratch", json!({ "on": true }));
        assert_eq!(s.link.0[4], json!({ "ask": "scratch", "on": true, "id": 5 }));
        s.link.0.remove(4);
        call(&mut s, "save_preset", json!({ "kind": "step", "name": "Trial", "layers": [6, 7] }));
        assert_eq!(s.link.0[4], json!({ "ask": "save_preset", "kind": "step", "name": "Trial", "layers": [6, 7], "id": 6 }));
        let r = call(&mut s, "list_params", json!({}));
        assert_eq!(r["isError"], true, "a target is needed");
    }

    #[test]
    fn play_notes_measures_what_it_played() {
        // Ours (2026-12-12): the meters are cleared, the notes played and let go, then read, so
        // the answer says how loud each sound came out.
        let mut s = Server::new(Echo(vec![]), false);
        let waited = std::rc::Rc::new(std::cell::Cell::new(0u64));
        let w = waited.clone();
        s.pause = Box::new(move |d| w.set(w.get() + d.as_millis() as u64));
        let r = call(&mut s, "play_notes", json!({ "notes": [55, 59, 62], "ms": 1000 }));
        assert_eq!(r["isError"], false, "{r}");
        let asks: Vec<&str> = s.link.0.iter().map(|q| q["ask"].as_str().unwrap()).collect();
        assert_eq!(asks, ["meters", "play", "meters"]);
        assert_eq!(s.link.0[0]["reset"], true);
        assert_eq!(s.link.0[2]["reset"], false);
        assert!(waited.get() >= 1000 + PLAY_TAIL_MS, "the notes and their release: {}", waited.get());
        let text: Value = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(text["meters"]["ask"], "meters", "the meters' answer rides along: {text}");
        let r = call(&mut s, "meters", json!({ "reset": true }));
        assert_eq!(r["isError"], false);
        assert_eq!(s.link.0[3], json!({ "ask": "meters", "reset": true, "id": 4 }));
        let ro = tool_list(true);
        assert!(ro["tools"].as_array().unwrap().iter().any(|t| t["name"] == "meters"), "reading the meters is allowed read-only");
        assert!(retry_safe(&json!({ "ask": "meters" })), "reading them again changes nothing");
        assert!(!retry_safe(&json!({ "ask": "meters", "reset": true })), "a reset asked twice loses the first's peaks");
    }

    #[test]
    fn play_notes_with_the_pedal_waits_for_the_pedal_and_passes_it_on() {
        let mut s = Server::new(Echo(vec![]), false);
        let waited = std::rc::Rc::new(std::cell::Cell::new(0u64));
        let w = waited.clone();
        s.pause = Box::new(move |d| w.set(w.get() + d.as_millis() as u64));
        let r = call(&mut s, "play_notes", json!({ "notes": [60], "ms": 500, "sustain_ms": 3000 }));
        assert_eq!(r["isError"], false, "{r}");
        assert_eq!(s.link.0[1]["sustain_ms"], 3000);
        assert!(waited.get() >= 3000 + PLAY_TAIL_MS, "the pedal's ring: {}", waited.get());
    }

    #[test]
    fn a_misspelt_argument_is_refused_by_name_not_dropped() {
        let mut s = Server::new(Echo(vec![]), false);
        let r = call(&mut s, "set_sound", json!({ "layer": 0, "level_bd": -4, "bogus": 1 }));
        assert_eq!(r["isError"], true);
        let text = r["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("level_bd") && text.contains("bogus") && text.contains("level_db"), "{text}");
        let r = call(&mut s, "list_params", json!({ "layer": 0, "fliter": "cut" }));
        assert_eq!(r["isError"], true);
        assert!(s.link.0.is_empty(), "nothing reached the engine");
    }

    #[test]
    fn a_target_of_the_wrong_type_is_refused_not_aimed_at_the_sound() {
        let mut s = Server::new(Echo(vec![]), false);
        let params = json!([{ "param": 0, "value": 0 }]);
        for args in [
            json!({ "rack": 1.5, "layer": 0, "params": params }),
            json!({ "rack": "1", "layer": 0, "params": params }),
            json!({ "rack": -1, "layer": 0, "params": params }),
            json!({ "layer": 0, "own_fx": "yes", "params": params }),
        ] {
            let r = call(&mut s, "set_params", args.clone());
            assert_eq!(r["isError"], true, "{args}");
        }
        assert!(s.link.0.is_empty(), "nothing reached the engine");
        call(&mut s, "set_params", json!({ "rack": null, "layer": 2, "own_fx": null, "params": params }));
        assert_eq!(s.link.0[0]["target"], json!({ "kind": "sound", "layer": 2 }), "a null is an argument left out");
    }

    #[test]
    fn the_newer_tools_become_control_questions() {
        let mut s = Server::new(Echo(vec![]), false);
        call(&mut s, "set_arp", json!({ "layer": 0, "pattern": "Alberti", "settings": { "rate": "eighth" } }));
        assert_eq!(s.link.0[0], json!({ "ask": "set_arp", "layer": 0, "pattern": "Alberti", "settings": { "rate": "eighth" }, "id": 1 }));
        call(&mut s, "set_morph", json!({ "layer": 1, "own_fx": true, "source": "wheel", "param": "Mix", "to": 0.8 }));
        assert_eq!(s.link.0[1]["target"], json!({ "kind": "insert", "layer": 1 }));
        assert_eq!(s.link.0[1]["to"], 0.8);
        call(&mut s, "set_step", json!({ "scene_ii": true }));
        assert_eq!(s.link.0[2], json!({ "ask": "set_step", "scene_ii": true, "id": 3 }));
        call(&mut s, "set_midi", json!({ "role": { "device": "KB", "role": "aux", "on": true } }));
        assert_eq!(s.link.0[3]["role"]["device"], "KB");
        call(&mut s, "list_device_sounds", json!({ "layer": 0, "category": "Grand" }));
        assert_eq!(s.link.0[4]["ask"], "device_sounds");
        call(&mut s, "set_settings", json!({ "limiter": false }));
        assert_eq!(s.link.0[5], json!({ "ask": "set_settings", "limiter": false, "id": 6 }));
        // Every tool has a question, and every question reads as the engine's.
        for t in tools() {
            let mut args = json!({ "layer": 0, "knob": 1, "row": 0, "song": 0, "step": 0, "program": 1, "settings": {}, "source": "wheel", "param": 0, "to": 1, "item": "x", "kind": "sound", "name": "n", "plugin": "p", "index": 0, "unit": 0, "type": 0, "on": true, "params": [{ "param": 0, "value": 0 }] });
            if t.name == "play_notes" {
                args["notes"] = json!([60]);
            }
            if t.name.ends_with("_setup") || t.name == "list_setups" {
                continue; // livectl on the unit, not a control question (tested apart)
            }
            if t.name == "set_pads" {
                args["song"] = json!(true);
            }
            if t.name == "level_match" {
                args["action"] = json!("match");
            }
            // Only the tool's own arguments (any other is refused).
            let props = t.schema["properties"].as_object().unwrap();
            args.as_object_mut().unwrap().retain(|k, _| props.contains_key(k));
            let mut q = question(t.name, &args, false).unwrap();
            q["id"] = 1.into();
            serde_json::from_value::<rig::control::Request>(q.clone()).unwrap_or_else(|e| panic!("{}: {e} in {q}", t.name));
        }
    }

    #[test]
    fn setups_go_to_livectl_on_the_unit() {
        let q = question("save_setup", &json!({ "name": "Band B", "samples": false }), false).unwrap();
        assert_eq!(q, json!({ "livectl": ["--setup-export", "--name", "Band B", "--no-samples"] }));
        assert!(question("save_setup", &json!({ "name": "--yes" }), false).is_err(), "no option slips in as a name");
        assert!(question("restore_setup", &json!({ "folder": "/media/sd/Live OS Setups/Band B", "confirm": false }), false).unwrap_err().contains("ask the player"));
        assert!(question("restore_setup", &json!({ "folder": "--yes", "confirm": true }), false).is_err());
        let q = question("restore_setup", &json!({ "folder": "/media/sd/Live OS Setups/Band B", "confirm": true }), false).unwrap();
        assert_eq!(q["livectl"][2], "--yes");
        assert!(question("save_setup", &json!({ "name": "x" }), true).is_err(), "read-only refuses it");
        // A line that is not SSH says so, as a tool error.
        let mut s = Server::new(Echo(vec![]), false);
        let r = call(&mut s, "list_setups", json!({}));
        assert_eq!(r["isError"], true);
        assert!(s.link.0.is_empty(), "nothing reached the control socket");
    }

    #[test]
    fn refusals_come_back_as_tool_errors() {
        let mut s = Server::new(Echo(vec![]), false);
        let r = call(&mut s, "undo", json!({}));
        assert_eq!(r["isError"], true);
        assert_eq!(r["content"][0]["text"], "Nothing to undo");
        let mut ro = Server::new(Echo(vec![]), true);
        let r = call(&mut ro, "goto", json!({ "song": 1, "step": 0 }));
        assert_eq!(r["isError"], true);
        assert!(ro.link.0.is_empty(), "nothing reached the engine");
    }

    /// Answers with a canned engine result, so a test sees what Claude gets back.
    struct Canned(Value);

    impl Link for Canned {
        fn ask(&mut self, q: &Value) -> Result<Value, String> {
            Ok(json!({ "id": q["id"], "ok": true, "result": self.0 }))
        }
    }

    fn result_of(r: &Value) -> Value {
        serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    #[test]
    fn library_comes_a_page_at_a_time() {
        let presets: Vec<Value> = (0..865).map(|i| json!({ "name": format!("p{i}"), "kind": "sound" })).collect();
        let mut s = Server::new(Canned(json!({ "presets": presets, "dir": "/lib" })), false);
        let r = result_of(&call(&mut s, "list_library", json!({})));
        assert_eq!(r["presets"].as_array().unwrap().len(), 50);
        assert_eq!((r["total"].clone(), r["next_offset"].clone(), r["dir"].clone()), (json!(865), json!(50), json!("/lib")));
        let r = result_of(&call(&mut s, "list_library", json!({ "offset": 850, "limit": 500 })));
        assert_eq!(r["presets"].as_array().unwrap().len(), 15);
        assert_eq!(r["presets"][0]["name"], "p850");
        assert_eq!(r["next_offset"], Value::Null);
        assert!(call(&mut s, "list_library", json!({})).to_string().len() < 20_000, "one page fits a tool result");
    }

    #[test]
    fn presets_come_filtered_and_paged() {
        let list: Vec<Value> = (0..1739).map(|i| json!([i, if i == 717 { "Papillon".to_string() } else { format!("P{i}") }])).collect();
        let mut s = Server::new(Canned(json!({ "current": 717, "presets": list })), false);
        let r = result_of(&call(&mut s, "list_presets", json!({ "layer": 0 })));
        assert_eq!((r["presets"].as_array().unwrap().len(), r["total"].clone(), r["next_offset"].clone(), r["current"].clone()), (50, json!(1739), json!(50), json!(717)));
        let r = result_of(&call(&mut s, "list_presets", json!({ "layer": 0, "filter": "papil" })));
        assert_eq!(r["presets"], json!([[717, "Papillon"]]));
    }

    #[test]
    fn every_reading_question_is_tried_again_after_the_line_broke_and_no_edit_is() {
        for t in tools() {
            if t.name.ends_with("_setup") || t.name == "list_setups" {
                continue; // livectl on the unit, never a control question
            }
            let props = t.schema["properties"].as_object().unwrap();
            let args = if props.contains_key("layer") { json!({ "layer": 0 }) } else { json!({}) };
            let mut q = question(t.name, &args, false).unwrap_or_else(|e| panic!("{}: {e}", t.name));
            assert_eq!(retry_safe(&q), !t.writes, "{}", t.name);
            q["id"] = 1.into();
            if let Ok(r) = serde_json::from_value::<rig::control::Request>(q) {
                assert_eq!(retry_safe(&json!({ "ask": serde_json::to_value(&r.ask).unwrap()["ask"] })), !r.ask.writes(), "{}: as the engine counts it", t.name);
            }
        }
    }
}

/// Lived closes a control connection idle for 12 hours (`live::control::Limits::DEFAULT`).
/// live-mcp opens a line idle for this long afresh before it asks, so an edit never meets a
/// closed line (it could not be sent again safely).
pub const REOPEN_AFTER_IDLE: std::time::Duration = std::time::Duration::from_secs(11 * 3600);

/// Whether a line idle for `idle` is opened afresh before the next question.
pub fn stale(idle: std::time::Duration) -> bool {
    idle >= REOPEN_AFTER_IDLE
}

#[cfg(test)]
mod idle_tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_line_idle_close_to_the_engines_limit_is_opened_again() {
        assert!(!stale(Duration::from_secs(60)));
        assert!(!stale(Duration::from_secs(10 * 3600)));
        assert!(stale(Duration::from_secs(11 * 3600)));
        // Well before the engine's 12 hours, so the engine never closes it first.
        assert!(REOPEN_AFTER_IDLE <= Duration::from_secs(12 * 3600 - 30 * 60));
    }
}
