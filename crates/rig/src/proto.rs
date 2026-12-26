// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The live engine's socket (`/run/mpc-live-os/engine.sock`): JSON lines both ways. The UI sends
//! `Cmd`s; the engine sends a `View` after every change (at most about 30 a second) and once to
//! every new connection. The engine owns the position in the set and the sounds; the UI shows
//! them and asks for changes. Without the engine (on a Mac) the UI keeps its own position.

use serde::{Deserialize, Serialize};

pub const ENGINE_SOCK: &str = "/run/mpc-live-os/engine.sock";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Cmd {
    /// Send the whole view now.
    Hello,
    Next,
    Prev,
    /// Song index (songs only) and position in its step sequence.
    Goto { song: usize, step: usize },
    /// The set file changed (a sync): read it again, keep the position as near as possible.
    ReloadSet,
    SelectLayer { layer: usize },
    /// A new layer on the current step with this plugin (folder name), full keyboard.
    AddLayer { plugin: String },
    RemoveLayer,
    /// The current step's sound `from` moves to place `to`, the others closing up: dragged on the
    /// Sound page or the Mixer (docs/simple-mode.md, free slots).
    MoveLayer { from: usize, to: usize },
    /// Sound `layer` of the current step is called `name` (empty: its plugin's name again).
    RenameLayer { layer: usize, name: String },
    /// The Play page's FX row is open (Q1-Q4 on reverb and delay for the lit sounds) or closed.
    PlayFx { on: bool },
    /// Another plugin for the selected layer (its sound starts from the plugin's default).
    SetPlugin { plugin: String },
    /// Preset browsing on the selected layer: by one or more, or straight to one.
    Program { delta: i32 },
    SetProgram { index: i32 },
    /// Ask for the selected layer's preset names (answered in the next view's `presets`).
    Presets,
    /// A parameter section of the selected layer (its page 0 on the Q-Links).
    Section { index: usize },
    /// The page of four parameters on the Q-Links, within the section.
    Page { delta: i32 },
    /// Turn a knob (1..=4) from the screen, in Q-Link ticks.
    Knob { knob: u8, delta: i32 },
    /// Zone of the selected layer.
    Zone { lo: u8, hi: u8 },
    /// Learn the zone: the next two keys played are its lowest and highest.
    LearnZone,
    Transpose { delta: i32 },
    Level { delta_db: f32 },
    Mute,
    /// The current step gets its own copy of the sounds it plays (until now another step's).
    OwnSounds,
    /// The current step plays another step's sounds again (its own are removed).
    ShareSounds,
    /// The current step plays the same sounds as step `step` of the song (its index in the
    /// song's steps), its own removed; None: the nearest earlier step's again.
    SameAs { step: Option<usize> },
    /// The line in, in the mix.
    LineLevel { delta_db: f32 },
    /// Turns the master limiter on or off.
    Limiter,
    /// The output boost to its next step (`engine::volume::BOOSTS_DB`: 0, +6, +12 dB).
    Boost,
    /// The engine stats sheet opened or closed: while it is open the view carries
    /// `View::engine_stats`, about once a second.
    EngineStats { open: bool },
    /// Level match (docs/set-levelling.md): the sheet opened or closed. While it is open the view
    /// carries `View::levels`.
    Levels { open: bool },
    /// Level match: propose a level for every measured song, to the set's middle. The proposals
    /// play at once and wait for `LevelsSave` or `LevelsRevert`.
    LevelsMatch,
    /// Keep the proposed levels.
    LevelsSave,
    /// Drop the proposed levels: the saved ones play again.
    LevelsRevert,
    /// Move the level of the song in row `row` of `View::levels` by `db` (a proposal, saved like
    /// the others). By row, not by id: an id is the setlist's text, never put in a command by hand.
    LevelsNudge { row: usize, db: f32 },
    /// Forget what was measured of the song in row `row` (it is measured again from now on).
    LevelsForget { row: usize },
    /// The screen's look: light (for daylight) or dark. Kept with the global settings.
    Look { light: bool },
    /// The screen's text size: 0 as designed, 1 large, 2 larger. Kept with the global settings.
    TextSize { size: u8 },
    /// Scenes in use or not (`sounds::Global::scenes`). Kept with the global settings.
    Scenes { on: bool },
    /// The sequencer in use or not (`sounds::Global::sequencer`), saved with the global settings.
    Sequencer { on: bool },
    /// Part `part` of the song muted or unmuted at its boundary (not saved).
    PartMute { part: usize },
    /// Part `part` plays into the next (`delta` 1) or previous layer of the step, saved.
    PartTarget { part: usize, delta: i32 },
    /// Look for MIDI files to import as parts (`PartsView::files`).
    PartsFiles,
    /// The song's parts from file `file` of `PartsView::files` (they replace its parts).
    PartsImport { file: usize },
    /// The song's parts removed.
    PartsClear,
    /// The parts start from bar 1 (`count_in`: as PLAY START, else as PLAY).
    PartsPlay { count_in: bool },
    /// The parts stop at the next bar (again within two seconds: now), as STOP.
    PartsStop,
    /// Variation `v` (0-3, A-D) applied, or with `store` the parts' mutes now kept as it.
    PartsVariation { v: usize, #[serde(default)] store: bool },
    /// MIDI clock to MIDI OUT on or off (`sounds::Global::clock_out`), saved.
    ClockOut { on: bool },
    /// The footswitch reads the wrong way round, or not (`sounds::Global::footswitch_reversed`), saved.
    FootswitchReversed { on: bool },
    /// The keybed moved `delta` octaves (the OCTAVE buttons), -4..+3 from C3..C6. Not saved.
    KeybedOctave { delta: i8 },
    /// The MPC's keys swap between the main sounds and the aux sounds (16 LEVELS, the KEYS key).
    /// Alone, the pick is saved (`sounds::Global::keybed_aux`); with a KEYS keyboard plugged in,
    /// it holds until that keyboard comes or goes.
    KeybedAux,
    /// Song edits written by themselves, or only on Save. Kept for older screens: on is
    /// `SaveMode { mode: Auto }`, off `Manual`.
    Autosave { on: bool },
    /// How song edits are kept (`sounds::SaveMode`), saved with the global settings.
    SaveMode { mode: crate::sounds::SaveMode },
    /// The selected sound's audio in (a vocoder's voice): "default" (the Settings choice),
    /// "auto", "line" or "usb".
    AudioIn { source: String },
    /// Where a vocoder's voice comes from: "auto" (a USB mic while one is plugged in, else the
    /// line in), "line" or "usb" (`sounds::VoiceIn`), saved.
    VoiceIn { source: String },
    /// The current song's edits not yet saved dropped: its sounds as last saved.
    Revert,
    /// The preset library read again (`View::library`): when its sheet opens.
    Library,
    /// A preset from the library (`kind` "sound" or "step", by name): a sound preset is added to
    /// the current step, a step preset takes the place of its sounds.
    LoadPreset { kind: String, name: String },
    /// Going through the library's presets of `kind` ("step" or "sound") one by one on the
    /// current step, from `from` (by name) or the first under `letter`, else the first. Nothing
    /// tried is saved: `TryEnd` puts the step back, `TryKeep` keeps the one playing. Already
    /// trying, it jumps there. Ours (2026-12-10).
    TryPresets {
        kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        letter: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
    },
    /// The next (`delta` 1) or previous (-1) preset while trying; it wraps around.
    TryMove { delta: i32 },
    /// The first preset of the next (1) or previous (-1) letter while trying.
    TryLetter { delta: i32 },
    /// The preset being tried stays on the step (and is saved as any edit is).
    TryKeep,
    /// Trying ends: the step plays what it had before.
    TryEnd,
    /// The selected sound ("sound") or the whole step ("step") saved in the library as a new
    /// preset: under `name`, or a name made from where it is ("Song · Verse"). A name taken
    /// already is refused (`UpdatePreset` writes over the one it came from).
    SavePreset {
        kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// The preset the selected sound ("sound") or the step ("step") came from, written over
    /// with how it is now (`library::update`). Ours (2026-12-09).
    UpdatePreset { kind: String },
    /// A preset moved to the library's trash.
    DeletePreset { kind: String, name: String },
    /// Sound `layer`'s scene button in the mixer, in turn: I and II, I only, II only. A step
    /// without a scene II gets one (a copy of scene I) first. Only with scenes on.
    SceneLayer { layer: usize },
    /// Sound `layer` soloed or not, from the mixer: with any solo on, only soloed sounds play.
    /// To test sounds; not saved, and gone when the step changes.
    LayerSolo { layer: usize },
    /// The selected sound's MIDI channel (`Layer::channel`) moved by `delta`: 0 (the MPC's own
    /// keys, any channel), 1..16.
    Channel { delta: i32 },
    /// A MIDI out layer on the current step (`midi::MidiOut`), to MIDI OUT on channel 1 unless
    /// another device is plugged in.
    AddMidiOut,
    /// The selected sound's MIDI settings, by `delta` (a switch flips on any delta):
    /// "input" (the device its channel comes from: any, then each input), "aux" (played by the
    /// aux keyboard), and on a MIDI out layer "device", "channel", "program" (none, then 1-128),
    /// "msb", "lsb" (none, then 0-127), "volume" (its level as controller 7), "pass:<switch>"
    /// (`midi::PASS_NAMES`).
    MidiLayer { field: String, delta: i32 },
    /// The selected sound's arp (`arp::Arp`), by `delta` (a switch flips on any delta): "add",
    /// "remove", "on", "mode", "mode_index" (`arp::Mode::ALL[delta]`), "rate", "gate", "octaves", "octave_dir", "swing", "fill",
    /// "velocity", "latch", "pedal_latches", "restart", "length" (lane steps 1-32) and
    /// "pattern" (`arp_lib::PATTERNS[delta]`), "midi_list" (look for MIDI files),
    /// "midi_file" (pick file `delta`), "midi_bar" (the bar the figure starts from), "midi_track"
    /// (the lane from track `delta` of the picked file), "step:<n>:<what>" for lane step n: "kind" (play, rest, tie), "accent", "octave", "pick",
    /// "long", "ratchet". "timing" flips the song between Free and Grid, "song_swing" moves the
    /// song's swing (`sounds::SongSounds`).
    ArpEdit { field: String, delta: i32 },
    /// The selected sound's scale lock (`harmony::ScaleLock`), by `delta` (a switch flips on any
    /// delta): "add", "remove", "mode", "key_from", "tonic", "minor", "scale", "wrong",
    /// "white_keys". Ours (2026-12-11).
    ScaleEdit { field: String, delta: i32 },
    /// Chord and key detection from the notes played on or off (`sounds::Global::chord_detect`), saved.
    ChordDetect { on: bool },
    /// The PADS window (`sounds::PadPerform`, MPC OS's Pad Perform): "on" (the pads play notes
    /// or not), "kind", "root", "scale", "octave", "chord", stepped by `delta`. Saved.
    /// Ours (2026-12-13).
    PadPerform { field: String, delta: i32 },
    /// The current step's tempo (`sounds::StepTempo`): "song", "follow" or "catch", saved with
    /// the song; "next" steps through them. Ours (2026-12-11).
    StepTempo { mode: String },
    /// Where a followed tempo is heard (`sounds::TempoSource`): "line", "line_left",
    /// "line_right" or "midi_clock", saved; "next" steps through them.
    TempoSource { source: String },
    /// The aux keyboard: "device" or "channel" by `delta` (`sounds::Global::aux_device`), saved.
    AuxKeyboard { field: String, delta: i32 },
    /// Turns `role` (`midi::Role::name`) on or off for MIDI device `device`, saved. Aux moves
    /// the aux keyboard to that device.
    MidiRole { device: String, role: String },
    /// All notes off, sustain off and all sound off on every channel of one device's output.
    MidiPanic { device: String },
    /// A device's profile (`midi::Shape`), saved: "transpose" by `delta` semitones, "touch"
    /// to the next curve (or `delta` 0..3 with "touch_set"), "sustain_invert", "half_damper"
    /// and "transport" toggled.
    DeviceShape { device: String, field: String, #[serde(default)] delta: i32 },
    /// The next control moved on `device` does `target` (`midi::Target::name`); the same
    /// target again stops learning.
    MapLearn { device: String, target: String },
    /// Forgets `device`'s learned control `row`.
    MapRemove { device: String, row: usize },
    /// Follow PC on or off (`sounds::Global::follow_pc`), saved.
    FollowPc { on: bool },
    /// Simple mode on or off (`sounds::Global::simple`, docs/simple-mode.md), saved.
    Simple { on: bool },
    /// The Play page shows the current song's chords (on) or its sounds; kept per song.
    Notes { on: bool },
    /// A program-change row for the current step, learning: the next program that comes in
    /// is its program.
    PatchAdd,
    /// Learn row `row` again (or stop learning it).
    PatchLearn { row: usize },
    PatchRemove { row: usize },
    /// The next pedal pressed does `action` (next_step, prev_step, next_song, prev_song).
    LearnPedal { action: String },
    ForgetPedals,
    /// Master EQ band 0 low, 1 mid, 2 high, by `delta_db`.
    Eq { band: u8, delta_db: f32 },
    /// Master high-pass filter stepped through `sounds::HPF_STOPS` by `delta`.
    Hpf { delta: i32 },
    /// Master mono mode cycled: off -> sum -> left -> off.
    Mono,
    /// The current step's FX unit (0 reverb, 1 delay): `param` "on" (switches it on or off),
    /// "level" (dB), "decay" (reverb), "time" (delay, note values), "feedback" (delay), by `delta`
    /// (dB, tenths, or places). Changing a setting switches the unit on.
    Fx { unit: u8, param: String, delta: f32 },
    /// The selected sound's send to FX unit `unit` set to `value` (0..=1), from its fader.
    SetSend { unit: u8, value: f32 },
    /// Every step of the current song gets the current step's FX (reverb, delay, racks).
    FxToSong,
    /// The selected sound's send to FX unit `unit` (0 reverb, 1 delay), by `delta` (0..=1).
    Send { unit: u8, delta: f32 },
    /// Starts or ends learning: controllers from MIDI IN (an instrument's knobs) are kept in the
    /// selected MIDI out layer and sent with its step, after its program.
    LearnCc,
    /// Forgets what the selected MIDI out layer learned.
    ForgetCc,
    /// Turns Keep value on or off for Perform Q-Link `knob` (1-4).
    KeepKnob { knob: u8 },
    /// Write the current song's sounds now.
    Save,
    Panic,
    /// The page the screen shows ("perform", "sound", "setlist"): the wheel browses presets only on
    /// the sound page, so a nudge during a song changes nothing.
    Screen { name: String },
    /// Help is open on the screen (or closed again): while it is, the MPC's buttons, pads and
    /// Q-Link touches are sent back as `help:<control>` asks instead of acting (STOP still stops),
    /// and the wheel steps through the help. Lapses by itself after a few idle minutes.
    Help { on: bool },
    /// The top bar's ? key shown (the default) or hidden (Settings, `sounds::Global::hide_help`).
    HelpKey { on: bool },
    /// The Samples, Chop and Clean screens (`docs/samples.md`).
    Samples { op: crate::samples::SampleOp },
    /// Pin the Sound page's Q-Link `knob` (1..=4, its parameter now) to the same Q-Link on the
    /// Perform page, or free it when it is pinned there already. SHIFT + touch on the hardware.
    PinKnob { knob: u8 },
    /// Turn a Perform page Q-Link (1..=4) from the screen, in Q-Link ticks.
    PerformKnob { knob: u8, delta: i32 },
    /// Put the Sound page's Q-Link `knob` (1..=4, its parameter now) on the same Q-Link of the
    /// selected sound's quick page, or take it off when it is there already.
    QuickKnob { knob: u8 },
    /// The selected layer's velocity curve: soft, normal, hard in turn.
    Curve,
    /// The velocities the selected layer answers to (as played, 1..=127).
    Velocity { lo: u8, hi: u8 },
    /// Bring the screen to a page ("perform", "sound", "setlist", "browser"), as the hardware
    /// buttons do. `Screen` is the screen reporting its page; this asks it to change.
    Show { name: String },
    /// Play a note on the current step's sounds, as the keybed would (velocity 0 = note-off): the
    /// screen's audition button and tests.
    Note { note: u8, velocity: u8 },
    /// Edit an FX rack's units on the Sound page; selecting a layer goes back to the sounds.
    EditRack { rack: usize },
    /// The chain the Sound page edits (a rack or the selected sound's own): unit `unit` (0..8)
    /// becomes type `kind` (`fxunits::TYPES` index, 0 Off), from the FX picker. Ours.
    FxType { unit: usize, kind: usize },
    /// Unit `unit` the next or previous type of its family (the big wheel on the picker).
    FxStep { unit: usize, delta: i32 },
    /// Unit `unit` bypassed, or on again with the type it had (its pedal's footswitch).
    FxBypass { unit: usize },
    /// Unit `unit` swaps places with the next (`delta` 1) or previous (-1) unit in use.
    FxMove { unit: usize, delta: i32 },
    /// The selected sound's FX plugins (effect plugins it plays through, `Layer::fx_plugins`):
    /// effect `plugin` added after the others, then edited on the Sound page. Ours (2026-12-13).
    AddFx { plugin: String },
    /// Edit its FX plugin `index` on the Sound page (selecting a sound goes back to it).
    EditFx { index: usize },
    /// Its FX plugin `index` bypassed, or on again.
    BypassFx { index: usize },
    /// Its FX plugin `index` swaps places with the next (`delta` 1) or previous (-1) one.
    MoveFx { index: usize, delta: i32 },
    /// Its FX plugin `index` taken out.
    RemoveFx { index: usize },
    /// The selected sound's own effect chain: added if it has none, then edited on the Sound page.
    Insert,
    /// The effects board of shared send `bus` (send 3 is 0) on the Sound page: its effect
    /// plugins and its rack's units. `AddFx`, `EditFx`, `BypassFx`, `MoveFx` and `RemoveFx` then
    /// work on that send; selecting a sound goes back to the sound's own board. Ours (2026-12-13).
    EditBus { bus: usize },
    /// Unit `unit` of the FX rack plugin on the board shown (the sound's own chain, or the
    /// send's rack): its knobs on the Q-Links. The sound's chain is added if it has none.
    EditUnit { unit: usize },
    /// Leaves the pedal being edited: the board shows no pedal's knobs.
    BoardOverview,
    /// Shared send `bus`'s return level, by `delta_db`.
    BusReturn { bus: usize, delta_db: f32 },
    RemoveInsert,
    /// The selected sound follows the expression pedal, or stops following it.
    Expression,
    /// The selected sound's level at the heel, by `delta_db`.
    ExpressionHeel { delta_db: f32 },
    /// The selected sound takes the sustain pedal, or stops taking it.
    Sustain,
    /// The selected sound takes pitch bend, or stops taking it.
    Bend,
    /// The selected sound takes the mod wheel (CC 1), or stops taking it.
    Modwheel,
    /// The selected sound takes channel and poly aftertouch, or stops taking it.
    Aftertouch,
    /// The selected sound's split fade, by `delta` keys.
    Fade { delta: i32 },
    /// The current song's transpose, by `delta` semitones.
    SongTranspose { delta: i32 },
    /// The current song's Gapless setting flips (`sounds::SongSounds::gapless`).
    SongGapless,
    /// The next controller moved becomes the expression pedal.
    LearnExpression,
    /// Perform Q-Link `knob` (1-4) follows the wheel, aftertouch, the pedal, then nothing, in
    /// turn; its targets' values now become the morph's start.
    MorphSource { knob: u8 },
    /// Its targets' values now become the morph's end.
    MorphEnd { knob: u8 },
    /// Learns morphs of `source` ("wheel", "aftertouch", "pedal", "q1".."q4"; "" ends): while
    /// on, that source's morphs sit at their ends, and each Sound page edit sets where the
    /// parameter goes with the source at full (a new morph starts where it was).
    MorphLearn { source: String },
    /// Takes away morph `index` (`MorphView::index`) of what the Sound page edits.
    MorphRemove { index: usize },
    /// Nudges morph `index` (`MorphView::index`) of what the Sound page edits: its start
    /// (`field` "from", the source at rest) or its end ("to", the source at full), by `delta`
    /// (plugin values 0..=1).
    MorphEdit { index: usize, field: String, delta: f32 },
    /// Copies morph `index` of what the Sound page edits to another `source` ("wheel",
    /// "aftertouch", "pedal", "q1".."q4"), with its own start and end; `all`: every morph of
    /// its source there, as a stage piano copies a source's morphs. The original stays.
    MorphCopy {
        index: usize,
        source: String,
        #[serde(default)]
        all: bool,
    },
    /// Every rotary speaker between slow and fast, as the rotary pedal does.
    Rotary,
    /// The step between scene I and II, as the scene pedal does; a step without a scene II
    /// gets one (a copy of scene I) and goes to it.
    Scene,
    /// Takes the step's scene II away: it plays scene I only again.
    ForgetScene,
    /// The selected sound's own panel (its plugin's MPC skin) on page `tab`; `None` closes it.
    /// While it is open the Q-Links turn the page's knobs, in banks of four (`Page` steps them).
    Panel { tab: Option<usize> },
    /// A parameter of the selected sound set from its panel (0..=1); the Q-Links move to the bank
    /// that holds it.
    PanelSet { param: i32, value: f32 },
    /// A control on the panel touched: the Q-Links move to the bank of four that holds it.
    PanelFocus { param: i32 },
    /// A double tap on a control of the Sound page or a panel: parameter `param` of the sound it
    /// edits goes back to its zero when it has one (a pan, a fine tune, a bipolar amount).
    ResetParam { param: i32 },
    /// The same for whatever the Sound page's Q-Link `knob` (1..=4) turns now.
    ResetKnob { knob: u8 },
    /// A native device panel's list shows category `index` (pianos or samples).
    S4Cat { index: usize },
    /// A native device panel shows tab `tab` (its name): the Q-Links turn that tab's settings.
    S4Tab { tab: String },
    /// A native device panel picks a piano or sample by its catalogue id.
    S4Pick { id: String },
    /// Plugins were installed or removed: list them again.
    Rescan,
    /// The Mixer page: a sound's level by `delta_db`, by its place in the step, leaving the
    /// selection alone.
    LayerLevel { layer: usize, delta_db: f32 },
    /// The Mixer page: mutes or unmutes a sound by its place in the step.
    LayerMute { layer: usize },
    /// A value tapped on the screen follows the big wheel: each detent runs `run` (a command's JSON
    /// with `%D` where its delta goes) with `%D` = detents × `step`. An empty `run` lets go; so does
    /// another page. Ours (2026-12-08): the wheel as an alternative to the Q-Links.
    Wheel { run: String, step: f32 },
    /// The power button went down (lived's reader of the input devices; also for tests).
    PowerKey,
    /// An answer to "Power off?": "save" (power off, unsaved songs saved first), "discard"
    /// (power off, unsaved edits dropped) or "cancel" (`live::power`).
    Power { choice: String },
    /// Stop and start lived again, at once (`live::setups`): a setup restore that waits for the
    /// start. Unsaved songs in Manual are saved first, so they are in the restore's backup.
    Restart,
}

/// The preset being tried (`Cmd::TryPresets`) and where it is in the list.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TryingView {
    /// "step" or "sound".
    pub kind: String,
    pub name: String,
    /// Where it was saved from ("Keyboard · Backup · Bank A").
    pub from: String,
    /// Its sounds' plugins, short names.
    pub sounds: Vec<String>,
    /// 1-based place in the list, and how many there are.
    pub index: usize,
    pub total: usize,
    /// The letter it files under ('#' for the rest).
    pub letter: String,
    /// Active source filter ("", "factory", "mine", "imported").
    #[serde(default)]
    pub source: String,
}

/// One preset of the library (`rig::library`) as the screen lists it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PresetView {
    /// "step" or "sound".
    pub kind: String,
    pub name: String,
    /// Where it was saved from ("Song · Verse").
    pub from: String,
    /// Its sounds' plugins, short names.
    pub sounds: Vec<String>,
    pub tags: Vec<String>,
}

/// The library preset a sound or a step came from (`sounds::PresetRef`), for the Sound page.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PresetLink {
    pub name: String,
    /// Changed since it was loaded, or last saved to that preset.
    #[serde(default)]
    pub changed: bool,
    /// No longer in the library (deleted or renamed): it can only be saved as a new one.
    #[serde(default)]
    pub gone: bool,
}

/// One of a sound's FX plugins (`Layer::fx_plugins`): its folder, and whether it is on (not
/// bypassed).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct FxPluginView {
    pub plugin: String,
    pub on: bool,
}

/// One pedal of an effects board (a sound's chain or a shared send's): a unit of the FX rack
/// plugin (`unit` 0..8, `kind` its `fxunits::TYPES` index, the kept one when bypassed) or an
/// effect plugin (`plugin`, its place). Ours (2026-12-13: one board everywhere).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PedalView {
    #[serde(default = "minus_one")]
    pub unit: i32,
    #[serde(default = "minus_one")]
    pub plugin: i32,
    #[serde(default)]
    pub kind: u16,
    /// What it is ("Twin Amp 1", "TriPhase Chorus"), and who made a plugin ("Proxi").
    pub name: String,
    #[serde(default)]
    pub maker: String,
    pub on: bool,
    /// Its knobs are on the Q-Links now.
    #[serde(default)]
    pub selected: bool,
    /// It has a panel of its own (a plugin's skin).
    #[serde(default)]
    pub panel: bool,
}

fn minus_one() -> i32 {
    -1
}

/// Neither a unit nor a plugin, as an old message without them reads.
impl Default for PedalView {
    fn default() -> Self {
        PedalView { unit: -1, plugin: -1, kind: 0, name: String::new(), maker: String::new(), on: false, selected: false, panel: false }
    }
}

/// One shared send after the reverb and the delay (send 3 is 0): its pedals and return level.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct BusView {
    pub pedals: Vec<PedalView>,
    pub return_db: f32,
    /// Its peak as it goes into the mix (linear, the Mixer's meter).
    #[serde(default)]
    pub peak: f32,
}

/// One unit of the chain the Sound page edits: its type (`fxunits::TYPES` index, the kept one
/// when bypassed) and whether it is on.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct UnitView {
    pub kind: u16,
    pub on: bool,
}

/// One parameter shown on the panel.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PanelParam {
    pub index: i32,
    pub name: String,
    pub value: f32,
    pub display: String,
}

/// The open panel: the plugin folder whose skin it draws, its page and Q-Link bank, and the values
/// of the parameters that page shows.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PanelView {
    pub folder: String,
    pub tab: usize,
    pub bank: usize,
    pub params: Vec<PanelParam>,
}

/// One parameter of a native device panel, as the plugin describes it (`{"q":"params"}`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct S4Param {
    pub index: i32,
    /// The name without its layer ("Timbre", "16'", "Osc Ctrl").
    pub field: String,
    pub value: f32,
    /// The field's own value: a step index, a number or dB.
    pub plain: f32,
    pub display: String,
    /// bool, choice, int, db or percent.
    pub kind: String,
    #[serde(default)]
    pub choices: Vec<String>,
    #[serde(default)]
    pub min: f32,
    #[serde(default)]
    pub max: f32,
}

impl S4Param {
    /// The host value (0..=1) that sets this parameter to its own value `plain`.
    /// How many settings apart its ends are when it moves in steps (a choice, a switch, a
    /// drawbar or an octave), `None` when it is continuous.
    pub fn steps(&self) -> Option<i32> {
        match self.kind.as_str() {
            "choice" => Some(self.choices.len().saturating_sub(1) as i32),
            "bool" => Some(1),
            "int" if self.max - self.min <= 24.0 => Some((self.max - self.min) as i32),
            _ => None,
        }
    }

    /// Its plain value as a step from its lowest setting (for `steps`).
    pub fn step_now(&self) -> i32 {
        match self.kind.as_str() {
            "int" => (self.plain - self.min).round() as i32,
            _ => self.plain.round() as i32,
        }
    }

    pub fn value_for(&self, plain: f32) -> f32 {
        let (lo, hi) = match self.kind.as_str() {
            "choice" => (0.0, self.choices.len().saturating_sub(1) as f32),
            "bool" => (0.0, 1.0),
            _ => (self.min, self.max),
        };
        if hi <= lo {
            return 0.0;
        }
        ((plain - lo) / (hi - lo)).clamp(0.0, 1.0)
    }

    /// The host value of its zero when its range runs from below zero to above it (a pan, a
    /// fine tune, a transpose), where a double tap brings it back. None for anything else: a
    /// level whose top is 0 dB has no middle to go back to.
    pub fn centre(&self) -> Option<f32> {
        let numeric = matches!(self.kind.as_str(), "int" | "db" | "percent" | "float" | "");
        (numeric && self.min < 0.0 && self.max > 0.0).then(|| self.value_for(0.0))
    }
}

/// A category of a native panel's list: pianos, samples or an oscillator's waves.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct S4Cat {
    pub name: String,
    pub items: u32,
    pub installed: u32,
    /// What OSC CTRL does in an oscillator category.
    #[serde(default)]
    pub hint: String,
}

/// One piano or sample of the chosen category; `id` is what a tap picks.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct S4Item {
    pub name: String,
    pub id: String,
    pub installed: bool,
    /// The size a tap picks ("XL 6.3"), and its MB when it needs fetching.
    pub label: String,
    pub current: bool,
}

/// A device's own panel, drawn by Live OS (2026-12-08: not the generic skin).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct S4View {
    /// piano, organ or synth.
    pub kind: String,
    /// The layer the device plays (A, B, C).
    pub layer: String,
    pub params: Vec<S4Param>,
    /// Piano categories, or sample categories while the oscillator plays samples.
    pub cats: Vec<S4Cat>,
    pub cat: usize,
    pub items: Vec<S4Item>,
    /// What the layer plays now ("White Grand · XL 6.3") and a fetch or load in progress.
    pub playing: String,
    pub status: String,
    /// The oscillator's categories for its type, and the waves of its category.
    pub osc_cats: Vec<S4Cat>,
    pub waves: Vec<String>,
    /// What goes where on the panel, from its file (`rig::panel`).
    #[serde(default)]
    pub panel: crate::panel::Panel,
}

/// Each layer's colour, on its pad (1-8) and on the screen ([r, g, b], 0..127 as the pads take it).
pub const LAYER_RGB: [[u8; 3]; 8] = [
    [127, 60, 0],   // orange
    [0, 100, 127],  // sky
    [110, 0, 127],  // violet
    [0, 127, 50],   // green
    [127, 0, 50],   // rose
    [127, 115, 0],  // yellow
    [0, 127, 120],  // teal
    [127, 127, 127], // white
];

/// One morph of what the Sound page edits.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MorphView {
    /// Its place in the list `Cmd::MorphRemove` takes.
    pub index: usize,
    /// "wheel", "aftertouch", "pedal", "q1".."q4".
    pub source: String,
    /// The parameter's name ("FX " first for its own chain's, seen from the sound).
    pub name: String,
    pub from: f32,
    pub to: f32,
    /// On the plugin the Sound page shows now (not the sound's chain seen from the sound).
    #[serde(default)]
    pub here: bool,
}

/// One Q-Link's parameter as shown.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct KnobView {
    pub name: String,
    pub display: String,
    pub value: f32,
    /// Perform Q-Links: Keep value is on.
    #[serde(default)]
    pub keep: bool,
    /// Perform Q-Links: what its morph follows ("wheel", "aftertouch", "pedal"), "" for none.
    #[serde(default)]
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct LayerView {
    pub name: String,
    pub plugin: String,
    pub preset: String,
    pub lo: u8,
    pub hi: u8,
    pub transpose: i8,
    pub level_db: f32,
    pub mute: bool,
    /// Plays on the step's scene II (true when the step has none).
    #[serde(default)]
    pub in_ii: bool,
    /// Plays on the step's scene I (true when the step has no scene II).
    #[serde(default)]
    pub in_i: bool,
    /// Its MIDI channel, 1-16; 0 the MPC's own keys (`Layer::channel`).
    #[serde(default)]
    pub channel: u8,
    /// Soloed (`Cmd::LayerSolo`).
    #[serde(default)]
    pub solo: bool,
    /// "loading", "ok", "restarting", "stopped".
    pub status: String,
    /// Peak of its output in the last view period, 0..1.
    pub peak: f32,
    /// Velocities it answers to, and its curve ("soft", "normal", "hard").
    #[serde(default)]
    pub vel_lo: u8,
    #[serde(default)]
    pub vel_hi: u8,
    #[serde(default)]
    pub curve: String,
    /// Sends to the FX units, 0..=1: reverb, delay.
    #[serde(default)]
    pub sends: Vec<f32>,
    /// Its own effect chain's units ("Compressor · Twin Amp 1"), when it has one.
    #[serde(default)]
    pub insert: Option<String>,
    /// The effect plugins it plays through after that, in order.
    #[serde(default)]
    pub fx_plugins: Vec<FxPluginView>,
    /// Its heel level when it follows the expression pedal, dB.
    #[serde(default)]
    pub expression: Option<f32>,
    #[serde(default = "yes")]
    pub sustain: bool,
    #[serde(default = "yes")]
    pub bend: bool,
    #[serde(default = "yes")]
    pub modwheel: bool,
    #[serde(default = "yes")]
    pub aftertouch: bool,
    /// True while a Wheel morph on this layer auto-suppresses raw CC 1 to its plugin.
    #[serde(default)]
    pub modwheel_morph: bool,
    /// True while an Aftertouch morph on this layer auto-suppresses raw aftertouch to its plugin.
    #[serde(default)]
    pub aftertouch_morph: bool,
    #[serde(default)]
    pub fade: u8,
    /// Its plugin has an MPC skin: it can show its own panel.
    #[serde(default)]
    pub panel: bool,
    /// Who plays it: "MPC keys", "Aux", "MIDI ch 2", "<device> ch 1" (`Layer::played_by`).
    #[serde(default)]
    pub played_by: String,
    /// The notes of the keyboard that plays it, lowest and highest (`midi::Shape::key_range`),
    /// when that keyboard's size is set: the screen draws that keyboard for it. None: the
    /// MPC's keys, or a keyboard of unknown size.
    #[serde(default)]
    pub keyboard: Option<(u8, u8)>,
    /// The device its channel comes from (empty: any input), and whether the aux keyboard plays it.
    #[serde(default)]
    pub input: String,
    #[serde(default)]
    pub aux: bool,
    /// The sound takes audio (a vocoder), and from where: "" the default, "auto", "line", "usb".
    #[serde(default)]
    pub takes_audio: bool,
    #[serde(default)]
    pub audio_in: String,
    /// An aux sound played by the MPC's keys instead (`Layer::aux_keys`).
    #[serde(default)]
    pub aux_keys: bool,
    /// A MIDI out layer's settings (None: a plugin's sound).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub midi_out: Option<MidiOutView>,
    /// Its arp, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arp: Option<crate::arp::Arp>,
    /// Its scale lock, when it has one (`Layer::scale`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<crate::harmony::ScaleLock>,
    /// The lock as it plays now: "E major", "Am7 chord", "no key" (empty without a lock).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub lock: String,
    /// The key the lock follows now ("E minor", "no key"), empty without a lock.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub lock_key: String,
    /// The pitch classes the lock lets through now (bit 0 = C), 0 without a lock or a key.
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    pub lock_notes: u16,
    /// The sources its morphs follow, in the order first set ("wheel pedal"), "" for none.
    #[serde(default)]
    pub morphs: String,
}

/// MIDI files an arp lane can come from (`Cmd::ArpEdit` "midi_list", "midi_file", "midi_track").
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ArpMidiView {
    pub files: Vec<String>,
    pub file: Option<usize>,
    pub tracks: Vec<ArpTrackView>,
    pub bar: u32,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ArpTrackView {
    pub track: u16,
    pub name: String,
    pub notes: usize,
}

/// A MIDI out layer as the screen shows it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MidiOutView {
    pub device: String,
    /// Plugged in now.
    pub present: bool,
    pub channel: u8,
    /// 1-128 as shown, None: no program change.
    pub program: Option<u16>,
    pub msb: Option<u8>,
    pub lsb: Option<u8>,
    pub volume: bool,
    /// `midi::PASS_NAMES` in order.
    pub pass: Vec<bool>,
    /// Settings it sends with its step (`MidiOut::send`).
    #[serde(default)]
    pub send: usize,
}

/// A row of the program-change table as the Rig page shows it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PatchView {
    /// "PC 12 · bank 0/3 · MIDI ch 2".
    pub label: String,
    /// "Harbour Lights · Chorus", or the ids when the song is not in this set.
    pub target: String,
    /// The song is in this set.
    pub here: bool,
    /// Waiting for a program to come in.
    pub learning: bool,
}

/// A MIDI device lived knows this run.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MidiDeviceView {
    pub name: String,
    pub input: bool,
    pub output: bool,
    pub present: bool,
    /// Its roles (`midi::Role::name`), set or default.
    #[serde(default)]
    pub roles: Vec<String>,
    /// MIDI came in from it / went out to it since the last view.
    #[serde(default)]
    pub rx: bool,
    #[serde(default)]
    pub tx: bool,
    /// The last message that came in, as a person reads it ("CC 64 = 127 · ch 1").
    #[serde(default)]
    pub last: String,
    /// Its profile: transpose, touch, sustain pedal, start/stop.
    #[serde(default)]
    pub shape: crate::midi::Shape,
    /// Its learned controls.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub maps: Vec<MapView>,
    /// The target it is learning a control for (`midi::Target::name`), or empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub learning: String,
}

/// A learned control on the device sheet.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MapView {
    /// "CC 21 · ch 1".
    pub control: String,
    /// "Perform Q1".
    pub target: String,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct View {
    pub song: usize,
    pub step: usize,
    /// The name of the step whose sounds play here, when not this step's own.
    pub shared_from: Option<String>,
    /// The step plays the sounds of a step picked for it (`Cmd::SameAs`), not the nearest
    /// earlier one's.
    #[serde(default)]
    pub same_as: bool,
    /// The song's steps that have their own sounds: index in the song's steps, and name.
    #[serde(default)]
    pub sound_steps: Vec<(usize, String)>,
    pub layers: Vec<LayerView>,
    pub selected: usize,
    /// The selected layer's parameter sections (`params::sections`), the current one, and the
    /// page of four in it.
    pub sections: Vec<String>,
    pub section: usize,
    pub page: usize,
    pub pages: usize,
    pub knobs: Vec<KnobView>,
    /// The morphs of what the Sound page edits, and the source being learned ("" when none).
    #[serde(default)]
    pub morphs: Vec<MorphView>,
    #[serde(default)]
    pub morph_learn: String,
    /// The Q-Link being touched (1..=4), so the screen can point at it.
    pub touched: u8,
    pub learning: bool,
    /// Edits not written yet (they are written two seconds after the last one).
    pub dirty: bool,
    /// Installed plugins (folder names).
    pub plugins: Vec<String>,
    /// The selected layer's presets, after a `Presets` command.
    pub presets: Vec<String>,
    pub program: i32,
    /// The learned pedals, one line each, and the action waiting for a pedal.
    #[serde(default)]
    pub pedals: Vec<String>,
    #[serde(default)]
    pub pedal_learning: Option<String>,
    /// Master EQ, dB: low, mid, high.
    #[serde(default)]
    pub eq: Vec<f32>,
    /// Master high-pass filter before EQ and limiter, Hz (0 = off).
    #[serde(default)]
    pub hpf_hz: u16,
    /// Master mono mode ("off", "sum", "left").
    #[serde(default)]
    pub mono: String,
    /// The current step's FX units (a step starts with both off): reverb on, its return dB and
    /// decay 0..1; delay on, its return dB, note ("1/8."), ms, feedback.
    #[serde(default)]
    pub reverb_on: bool,
    #[serde(default)]
    pub delay_on: bool,
    #[serde(default)]
    pub reverb_db: f32,
    #[serde(default)]
    pub reverb_decay: f32,
    #[serde(default)]
    pub delay_db: f32,
    #[serde(default)]
    pub delay_note: String,
    #[serde(default)]
    pub delay_ms: f32,
    #[serde(default)]
    pub delay_feedback: f32,
    pub line_db: f32,
    /// The master limiter, and its deepest gain reduction since the last view (dB, 0 or less).
    #[serde(default)]
    pub limiter: bool,
    /// The output boost before the master EQ and limiter, dB (0, 6 or 12; Global, saved).
    #[serde(default)]
    pub boost_db: f32,
    /// The screen's look, light or dark (Global, saved).
    #[serde(default)]
    pub light: bool,
    /// The screen's text size, 0 to 2 (Global, saved).
    #[serde(default)]
    pub text_size: u8,
    /// The top bar's ? key hidden (Global, saved; Settings). Shown by default.
    #[serde(default)]
    pub hide_help: bool,
    /// Scenes in use (Global, saved): the mixer shows its II buttons.
    #[serde(default)]
    pub scenes: bool,
    /// REC: controllers from MIDI IN are kept in the selected MIDI out layer (`Cmd::LearnCc`).
    #[serde(default)]
    pub learning_cc: bool,
    /// MIDI clock goes to MIDI OUT (Global, saved).
    #[serde(default)]
    pub clock_out: bool,
    /// The footswitch reads the wrong way round (Global, saved).
    #[serde(default)]
    pub footswitch_reversed: bool,
    /// Chord and key detection from the notes played (Global, saved).
    #[serde(default)]
    pub chord_detect: bool,
    /// The PADS window (MPC OS's Pad Perform).
    #[serde(default)]
    pub pads: PadsView,
    /// The key heard from the notes played ("Em"), empty when none yet or detection is off.
    #[serde(default)]
    pub heard_key: String,
    /// The chord held now or last ("Am7", "C/E"), empty when none or detection is off.
    #[serde(default)]
    pub chord: String,
    /// The current step's tempo setting ("song", "follow", "catch"; `sounds::StepTempo`).
    #[serde(default)]
    pub step_tempo: String,
    /// Tempo following: "" off, "search", "lock" or "hold"; the tempo followed (0 none yet).
    #[serde(default)]
    pub follow: String,
    #[serde(default)]
    pub tempo_followed: f64,
    /// Where a followed tempo is heard (`sounds::TempoSource::as_str`), and as the screen says it.
    #[serde(default)]
    pub tempo_source: String,
    #[serde(default)]
    pub tempo_source_label: String,
    /// A sound of the step is an aux sound played by the MPC's keys (`Layer::aux_keys`).
    #[serde(default)]
    pub keys_as_aux: bool,
    /// The MPC's keys play the aux sounds now (`Cmd::KeybedAux`), and whether a KEYS keyboard
    /// plugged in put them there (it plays the main sounds).
    #[serde(default)]
    pub keybed_aux: bool,
    #[serde(default)]
    pub keybed_auto: bool,
    /// The aux keyboard (`Cmd::AuxKeyboard`), and whether it is plugged in now.
    #[serde(default)]
    pub aux_device: String,
    #[serde(default)]
    pub aux_channel: u8,
    #[serde(default)]
    pub aux_present: bool,
    /// The step has layers the aux keyboard plays.
    #[serde(default)]
    pub has_aux: bool,
    /// The MIDI devices met this run (not the MPC's keys).
    #[serde(default)]
    pub midi_devices: Vec<MidiDeviceView>,
    /// Devices the step's sounds need that are not plugged in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub midi_missing: Vec<String>,
    /// Simple mode (`Cmd::Simple`), and whether the Play page shows the song's chords (`Cmd::Notes`).
    #[serde(default)]
    pub simple: bool,
    #[serde(default)]
    pub notes: bool,
    /// The preset the Play page's wheel has turned to, not loaded until the wheel is pushed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browse: Option<String>,
    /// Presets being tried one by one (`Cmd::TryPresets`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trying: Option<TryingView>,
    /// The Play page's FX row is open: Q1-Q4 turn the reverb and delay of the lit sounds.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub play_fx: bool,
    /// Follow PC and its program-change table (`Cmd::FollowPc`, `Cmd::PatchAdd`).
    #[serde(default)]
    pub follow_pc: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patches: Vec<PatchView>,
    /// The keybed's octave move (`Cmd::KeybedOctave`): its keys are C3..C6 moved this many.
    #[serde(default)]
    pub keybed_octave: i8,
    /// The keys held down now on the keybed and the keyboards that play sounds, by the note
    /// they play (after the octave move), lowest first: the screen's keyboards light them.
    #[serde(default)]
    pub keys_down: Vec<u8>,
    /// How song edits are kept (`sounds::SaveMode`). Not Auto: `dirty` stays while the song
    /// has edits (Save and Revert, or Revert only when Locked).
    #[serde(default)]
    pub save_mode: crate::sounds::SaveMode,
    /// Songs with edits not yet saved (saving by hand), by title.
    #[serde(default)]
    pub unsaved: Vec<String>,
    /// The power button's prompt (`live::power`): 0 none, 1 asking "Power off?", 2 powering off.
    #[serde(default)]
    pub power: u8,
    /// Seconds until the prompt closes by itself.
    #[serde(default)]
    pub power_left: u8,
    /// The preset library: step presets, then sound presets, each by name. Sent only when it
    /// changed and to a new screen (None: as before).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<Vec<PresetView>>,
    /// The library preset the selected sound came from, and the step's (`PresetLink`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound_preset: Option<PresetLink>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_preset: Option<PresetLink>,
    /// The names the save sheet offers a new preset: the selected sound's, then the step's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub save_names: Vec<String>,
    /// The sample screens, when they changed (None: as before).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub samples: Option<crate::samples::SamplesView>,
    /// The pad board, while the Samples sheet shows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board: Option<crate::samples::BoardView>,
    /// The edited sample's waveform, when the sample or its window changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wave: Option<crate::samples::Wave>,
    /// Where the sample preview plays, as a frame of the edited sample (None: stopped).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playhead: Option<u64>,
    #[serde(default)]
    pub limit_db: f32,
    pub line_peak: f32,
    pub out_peak: f32,
    /// Where a vocoder's voice comes from (`Cmd::VoiceIn`): "auto", "line" or "usb".
    #[serde(default)]
    pub voice_in: String,
    /// The USB audio input plugged in now ("Yeti · 48 kHz mono"), and its level since the last view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usb_audio: Option<String>,
    #[serde(default)]
    pub usb_peak: f32,
    /// A short status line ("Saved", "JN-106 loading").
    pub message: String,
    /// A page the hardware asked for (SOUNDS, MAIN, BROWSER): the screen goes there when
    /// `screen_seq` changes.
    #[serde(default)]
    pub screen: String,
    #[serde(default)]
    pub screen_seq: u32,
    /// The parameter colour of each section, as on pads 9-16 ([r, g, b], 0..127).
    #[serde(default)]
    pub section_rgb: Vec<[u8; 3]>,
    /// The Perform page's four Q-Links (an empty name: nothing pinned there).
    #[serde(default)]
    pub perform: Vec<KnobView>,
    /// Per Sound page Q-Link: its parameter is pinned to the same Perform Q-Link.
    #[serde(default)]
    pub pinned: Vec<bool>,
    /// Per Sound page Q-Link: its parameter is on the same Q-Link of the sound's quick page.
    #[serde(default)]
    pub quick: Vec<bool>,
    /// Memory the unit can still give, MB (None: unknown).
    #[serde(default)]
    pub mem_free_mb: Option<u64>,
    /// Audio dropouts (output or line-in xruns) since lived started.
    #[serde(default)]
    pub dropouts: u64,
    /// A dropout happened in the last minute.
    #[serde(default)]
    pub dropout_recent: bool,
    /// The render loop's busiest period since the last view, % of the time a period lasts.
    #[serde(default)]
    pub load_pct: u32,
    /// Blocks a plugin gave late or not at all since lived started while its sound was heard: each is a short gap in that
    /// one sound (faded, not a click), and never shows as a dropout or in the load.
    #[serde(default)]
    pub late: u64,
    /// Every block a plugin gave late since lived started, heard or not (`late` is the heard ones:
    /// a gap while the sound was playing). For the engine stats and diagnosis.
    #[serde(default)]
    pub late_total: u64,
    /// A plugin was late in the last minute.
    #[serde(default)]
    pub late_recent: bool,
    /// The step's instruments were measured needing this much of a block on the busiest big
    /// core, spread at best: shown, steady, from 90 (too heavy: a sound would miss blocks) until
    /// the step is edited. 0: not too heavy, or not measured.
    #[serde(default)]
    pub step_heavy_pct: u32,
    /// The plugin that was late most in the last minute, "" when none was.
    #[serde(default)]
    pub late_who: String,
    /// The engine stats, while the sheet is open (`Cmd::EngineStats`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_stats: Option<EngineStatsView>,
    /// Level match, while its sheet is open (`Cmd::Levels`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub levels: Option<LevelsView>,
    /// Level match: songs measured, and whether proposed levels wait to be saved.
    #[serde(default)]
    pub levels_measured: u32,
    #[serde(default)]
    pub levels_pending: bool,
    /// ARP is held: the Q-Links are the arp's rate, gate, octaves and fill (swing with SHIFT).
    #[serde(default)]
    pub arp_held: bool,
    /// SHIFT is held (the arp strip names Q4 Swing then).
    #[serde(default)]
    pub shift: bool,
    /// The song plays to the grid (`sounds::Timing::Grid`), and its swing (50 straight).
    #[serde(default)]
    pub song_grid: bool,
    #[serde(default)]
    pub song_swing: f32,
    /// The ARP tab's MIDI import: files found, the one picked, its tracks, the bar it starts from.
    #[serde(default)]
    pub arp_midi: ArpMidiView,
    /// The FX racks, each as its units' types ("Hall · Delay"), "" for one with none on.
    #[serde(default)]
    pub racks: Vec<String>,
    /// The selected sound's panel, while it is open.
    #[serde(default)]
    pub panel: Option<PanelView>,
    /// A device's own panel, while it is open (instead of `panel`).
    #[serde(default)]
    pub s4: Option<S4View>,
    /// Where plugins are installed (`VST2 Plugins`).
    #[serde(default)]
    pub plugins_dir: String,
    /// The rack the Sound page edits instead of the selected layer.
    #[serde(default)]
    pub editing_rack: Option<usize>,
    /// The Sound page edits the selected sound's own effect chain.
    #[serde(default)]
    pub editing_insert: bool,
    /// The Sound page edits the selected sound's FX plugin at this place.
    #[serde(default)]
    pub editing_fx: Option<usize>,
    /// Installed effect plugins (folder names), for a sound's FX plugins.
    #[serde(default)]
    pub effects: Vec<String>,
    /// There is an FX rack plugin (`devices.json`): a sound can have its own chain of units.
    #[serde(default)]
    pub has_rack_plugin: bool,
    /// The effects board the Sound page's FX tab shows: the selected sound's pedals (its own
    /// chain's units, then its effect plugins), or a shared send's when `board_bus` is set.
    #[serde(default)]
    pub fx_pedals: Vec<PedalView>,
    #[serde(default)]
    pub board_bus: Option<usize>,
    /// The shared sends after the reverb and the delay, for the FX page.
    #[serde(default)]
    pub buses: Vec<BusView>,
    /// The units of the chain being edited (a rack or an own chain), all eight; empty otherwise.
    /// The unit whose knobs the Q-Links turn is `section`.
    #[serde(default)]
    pub units: Vec<UnitView>,
    /// The current song's transpose, semitones.
    #[serde(default)]
    pub song_transpose: i8,
    /// The current song has Gapless off (`sounds::SongSounds::gapless`).
    #[serde(default)]
    pub song_gapless_off: bool,
    /// The songs (set indexes) whose change is not gapless: Gapless off, or they share a Stage
    /// 4 with a song beside them for want of memory. Only songs loaded now are known.
    #[serde(default)]
    pub not_gapless: Vec<usize>,
    /// The expression pedal: its controller, where it is (0..1), and whether the next
    /// controller moved is learned as it.
    #[serde(default)]
    pub expression_cc: u8,
    #[serde(default)]
    pub expression: f32,
    #[serde(default)]
    pub expression_learning: bool,
    /// The rotary speakers were last switched to fast.
    #[serde(default)]
    pub rotary_fast: bool,
    /// The step's scene: 0 it has no scene II, 1 scene I of two, 2 scene II. The layers'
    /// `mute` is the scene shown's.
    #[serde(default)]
    pub scene: u8,
    /// `plugins` and `presets` are left empty because they are as in the last
    /// view: they are sent when they change and to a new screen, not 12 times a second.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lists_same: bool,
    /// The tempo tapped on TAP TEMPO for the current song, which the plugins and the delay follow.
    #[serde(default)]
    pub tempo_tapped: Option<f64>,
    /// The Mixer page: the mix's peak before the master EQ and limiter (above 1.0 it clips
    /// without the limiter), each FX unit's return peak (reverb, delay), and the main out's
    /// spectrum in dBFS (`engine::spectrum`: 32 bands, 40 Hz to 16 kHz), all since the last view.
    #[serde(default)]
    pub mix_peak: f32,
    #[serde(default)]
    pub fx_peaks: Vec<f32>,
    #[serde(default)]
    pub spectrum: Vec<f32>,
    /// The sequencer is in use (Global, saved; Settings).
    #[serde(default)]
    pub sequencer: bool,
    /// The PARTS tab: the current song's parts (None while the sequencer is off).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parts: Option<PartsView>,
}

/// The sequencer's parts for the PARTS tab.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PartsView {
    /// The parts run (PLAY / PLAY START until STOP).
    pub playing: bool,
    /// The song plays to the grid (count-in, click); else Free.
    pub grid: bool,
    /// Bars of count-in PLAY START gives in a Grid song.
    pub count_in: u8,
    /// Bar (1-based; 0 and below in the count-in, 0 when stopped) and beat in it (1-based).
    pub bar: i32,
    pub beat: u8,
    pub lanes: Vec<PartLane>,
    /// Variations A-D: the parts each mutes (a bit per part), -1 not stored; the one the mutes
    /// match now (-1 none).
    #[serde(default)]
    pub variations: Vec<i32>,
    #[serde(default)]
    pub variation: i32,
    /// TRACK MUTE is held (the pads are the parts pads), FILL is held, NEXT SEQ vamps.
    #[serde(default)]
    pub held: bool,
    #[serde(default)]
    pub fill: bool,
    #[serde(default)]
    pub vamp: bool,
    /// MIDI files an import can take, after `Cmd::PartsFiles`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

/// One part on the PARTS tab.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PartLane {
    pub name: String,
    /// The layer it plays into.
    pub target: String,
    /// The clip it plays ("" when stopped).
    pub clip: String,
    /// "playing", "queued", "stopped", "muted" or "no layer" (the step has no such layer).
    pub state: String,
    /// How far into its clip, 0..=1000.
    pub permille: u16,
    pub clips: u16,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_tagged_json() {
        assert_eq!(serde_json::to_string(&Cmd::Goto { song: 2, step: 1 }).unwrap(), r#"{"cmd":"goto","song":2,"step":1}"#);
        assert_eq!(serde_json::from_str::<Cmd>(r#"{"cmd":"next"}"#).unwrap(), Cmd::Next);
        let v = View { song: 1, message: "Saved".into(), ..Default::default() };
        assert_eq!(serde_json::from_str::<View>(&serde_json::to_string(&v).unwrap()).unwrap(), v);
    }
}

/// Level match (docs/set-levelling.md): each song of the set with what was measured of it while
/// it played, and its level. Loudness is LUFS as the song's sounds play before its level and the
/// master volume; `heard` adds the level that plays now.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LevelsView {
    /// The set's middle (the median of the measured songs as heard), LUFS: what Match aims at.
    /// None until two songs are measured.
    pub target: Option<f32>,
    pub songs: Vec<LevelRow>,
    /// Proposed levels play and wait to be saved.
    pub pending: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LevelRow {
    pub song_id: String,
    pub title: String,
    /// The song playing now.
    pub current: bool,
    /// Seconds measured with sound.
    pub seconds: f32,
    /// Its loudness before its level, and as heard with the level that plays now (None: not
    /// measured long enough).
    pub loudness: Option<f32>,
    pub heard: Option<f32>,
    /// Its saved level, dB, and the proposed one if it differs.
    pub level_db: f32,
    pub proposed_db: Option<f32>,
    /// Its loudest moment before its level, dBFS.
    pub peak_db: Option<f32>,
    /// Between its loudest and quietest step, dB, when two steps were measured.
    pub spread_db: Option<f32>,
    /// What to look at, "" when nothing: very quiet, the level at its end, steps far apart.
    pub note: String,
}

/// The engine stats sheet: where the time of each block goes, and the memory. Percentages are of
/// one period, the time a block may take: a host over 100% missed that block (a gap in its sound).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EngineStatsView {
    /// Frames per block and the time one may take, µs.
    pub block: u32,
    pub period_us: u32,
    /// The render loop's busiest period, and output dropouts so far.
    pub load_pct: u32,
    pub dropouts: u64,
    /// MemAvailable and MemFree, MB (None: unknown).
    pub mem_available_mb: Option<u64>,
    pub mem_free_mb: Option<u64>,
    /// The cores that run plugin hosts.
    pub cores: Vec<CoreStat>,
    /// Every running plugin host, the current step's first.
    pub hosts: Vec<HostStat>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CoreStat {
    pub cpu: u32,
    /// Hosts pinned to it, and of those the ones the current step plays.
    pub hosts: u32,
    pub playing: u32,
    /// Its busiest block lately (its hosts' times added up), and the worst in the last minute.
    pub busiest_pct: u32,
    pub worst_minute_pct: u32,
    /// How busy it was since the last look, all processes.
    pub use_pct: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostStat {
    pub slot: u32,
    /// What it is ("Piano device", "FX rack 1") and the core it is pinned to.
    pub name: String,
    pub cpu: Option<u32>,
    /// The current step plays it.
    pub playing: bool,
    /// Blocks it missed: since the start, and in the last minute.
    pub late: u64,
    pub late_minute: u64,
    /// Its longest block lately, 99th percentile lately, and the longest in the last minute.
    pub peak_pct: u32,
    pub p99_pct: u32,
    pub worst_minute_pct: u32,
    /// Resident memory, and major page faults (reads from storage) in the last minute.
    pub rss_mb: Option<u64>,
    pub faults_minute: u64,
    /// The audio bus it takes in (a chain's or rack's bus, line in), as the brain last set it.
    #[serde(default)]
    pub input: Option<u8>,
    /// Blocks in the last minute its plugin ran for MIDI, and for audio in alone: a host meant to
    /// idle (a sound loaded ahead) should show neither.
    #[serde(default)]
    pub woke_midi_minute: u64,
    #[serde(default)]
    pub woke_input_minute: u64,
}

fn is_zero_u16(v: &u16) -> bool {
    *v == 0
}

/// The PADS window: what the pads play while they play notes (`sounds::PadPerform`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PadsView {
    /// The pads play notes now.
    pub on: bool,
    /// "Chromatic", "Notes", "Chords", "Chromatic chords".
    pub kind: String,
    /// "Song" or a note name ("E").
    pub root: String,
    /// The scale's label ("Key's own", "Dorian").
    pub scale: String,
    pub octave: i8,
    /// The chord type ("1-3-5", "Minor7"), empty for one note a pad.
    pub chord: String,
    /// In words: "Chords 1-3-5 in E minor".
    pub label: String,
    /// The bank shown, 0..8 (A-H).
    pub bank: u8,
    /// What pads 1-16 of the bank play: a note or a chord name, empty when silent.
    pub names: Vec<String>,
}
